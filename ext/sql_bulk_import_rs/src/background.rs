//! Runs work on a background thread while the calling Ruby thread waits for it without the GVL.
//!
//! Waiting separately from the work is what makes it interruptible: when Ruby wants the thread's
//! attention it can go and handle that, and then either cancel the work or carry on waiting.

use std::{
    any::Any,
    error::Error,
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::null_mut,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

use tokio_util::sync::CancellationToken;

/// How long to wait for cancelled work to stop before raising in Ruby regardless. It normally stops
/// immediately, but could be stuck in a system call such as reading from a pipe.
const CANCEL_TIMEOUT: Duration = Duration::from_secs(5);

/// How often to return to Ruby while waiting, even without an interrupt.
///
/// Before Ruby 3.3, signals are passed on by whichever Ruby thread is idle, or by a helper thread that
/// Ruby starts for a blocking call if there are no other threads. If the others finish during the
/// call then nothing does, and Ctrl-C would be ignored, until another call starts the helper.
const SIGNAL_CHECK_INTERVAL: Duration = Duration::from_millis(250);

struct State<T> {
    result: Option<Result<T, String>>,
    interrupted: bool,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    changed: Condvar,
}

impl<T> Shared<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Runs async work to completion and returns its result, or raises its error in Ruby.
///
/// If the Ruby thread is interrupted by an exception (such as from `Timeout`, `Thread#raise` or
/// Ctrl-C) or killed, the token is cancelled and the interrupt takes effect once the work stops.
/// Signals whose handlers don't raise leave the work running.
///
/// The work must not use Ruby, and owns all its data as it could outlive this call.
pub fn run<T, F, Fut>(work: F) -> Result<T, magnus::Error>
where
    T: Send + 'static,
    F: FnOnce(CancellationToken) -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, Box<dyn Error>>>,
{
    let cancel = CancellationToken::new();
    let shared = Arc::new(Shared {
        state: Mutex::new(State { result: None, interrupted: false }),
        changed: Condvar::new(),
    });

    let worker_cancel = cancel.clone();
    let worker_shared = Arc::clone(&shared);
    thread::Builder::new()
        .name("sql-bulk-import".to_string())
        .spawn(move || {
            let result = catch_panic(|| {
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
                runtime.block_on(work(worker_cancel))
            });
            worker_shared.lock().result = Some(result.map_err(|e| e.to_string()));
            worker_shared.changed.notify_all();
        })
        .map_err(|e| runtime_error(e.to_string()))?;

    loop {
        if let Some(result) = shared.lock().result.take() {
            return result.map_err(runtime_error);
        }
        if let Err(interrupt) = wait_for_change(&shared) {
            cancel.cancel();
            wait_until_stopped(&shared);
            return Err(interrupt);
        }
    }
}

/// Resolves to an error if the token is cancelled before the future completes, dropping the future
pub async fn cancellable<T>(
    cancel: &CancellationToken,
    future: impl Future<Output = Result<T, Box<dyn Error>>>,
) -> Result<T, Box<dyn Error>> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err("Cancelled".into()),
        result = future => result,
    }
}

/// Handles pending interrupts, then waits for a result or another interrupt, but not indefinitely.
/// Returns an error if handling an interrupt raised one.
fn wait_for_change<T>(shared: &Shared<T>) -> Result<(), magnus::Error> {
    let data = shared as *const Shared<T> as *mut c_void;

    // Both functions can raise, which jumps over stack frames without running destructors, so they
    // must be protected and nothing within the closure can need dropping. The second should not,
    // but in Ruby 3.1 it can while stopping the thread it uses to call `interrupt`.
    magnus::rb_sys::protect(|| unsafe {
        rb_sys::rb_thread_check_ints();
        rb_sys::rb_thread_call_without_gvl2(Some(wait::<T>), data, Some(interrupt::<T>), data);
        rb_sys::Qnil.into()
    })?;

    Ok(())
}

fn wait_until_stopped<T>(shared: &Shared<T>) {
    let data = shared as *const Shared<T> as *mut c_void;
    unsafe {
        rb_sys::rb_thread_call_without_gvl2(Some(wait_with_timeout::<T>), data, None, null_mut());
    }
}

// Ruby calls these functions with the pointer to `Shared` given above, which `run` keeps alive

unsafe extern "C" fn wait<T>(data: *mut c_void) -> *mut c_void {
    let shared = unsafe { &*(data as *const Shared<T>) };
    let (mut state, _) = shared
        .changed
        .wait_timeout_while(shared.lock(), SIGNAL_CHECK_INTERVAL, |state| {
            state.result.is_none() && !state.interrupted
        })
        .unwrap_or_else(PoisonError::into_inner);
    state.interrupted = false;
    null_mut()
}

unsafe extern "C" fn wait_with_timeout<T>(data: *mut c_void) -> *mut c_void {
    let shared = unsafe { &*(data as *const Shared<T>) };
    drop(shared.changed.wait_timeout_while(shared.lock(), CANCEL_TIMEOUT, |state| state.result.is_none()));
    null_mut()
}

unsafe extern "C" fn interrupt<T>(data: *mut c_void) {
    let shared = unsafe { &*(data as *const Shared<T>) };
    shared.lock().interrupted = true;
    shared.changed.notify_all();
}

/// Without this a panic would only end the background thread, leaving Ruby waiting forever
fn catch_panic<T>(f: impl FnOnce() -> Result<T, Box<dyn Error>>) -> Result<T, Box<dyn Error>> {
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|payload| Err(format!("Internal error: {}", panic_message(&*payload)).into()))
}

fn panic_message(payload: &(dyn Any + Send)) -> &str {
    if let Some(message) = payload.downcast_ref::<&str>() {
        message
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message
    } else {
        "unknown panic"
    }
}

fn runtime_error(message: String) -> magnus::Error {
    magnus::Error::new(magnus::exception::runtime_error(), message)
}
