use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
};

/// A file that only appears at its path, replacing any existing one, once it is complete.
///
/// It is written under a temporary name in the same directory, which is removed if this is dropped
/// before finishing.
pub struct OutputFile {
    target: PathBuf,
    temporary: Option<PathBuf>,
}

impl OutputFile {
    pub fn create(path: &Path) -> io::Result<(Self, File)> {
        // Write through symlinks rather than replacing them
        let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let existing = fs::metadata(&target).ok();

        // Things like pipes and /dev/stdout can't be replaced
        if existing.as_ref().is_some_and(|metadata| !metadata.is_file()) {
            return Self::create_directly(target);
        }

        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let temporary = target.with_file_name(format!(
            ".sql-bulk-import-{}-{}.partial",
            process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let file = match OpenOptions::new().write(true).create_new(true).open(&temporary) {
            Ok(file) => file,
            // The existing file may be writable although its directory is not
            Err(e) if e.kind() == ErrorKind::PermissionDenied && existing.is_some() => {
                return Self::create_directly(target);
            }
            Err(e) => return Err(e),
        };
        let output = Self { target, temporary: Some(temporary) };

        if let Some(metadata) = existing {
            // Replacing a file must not get around it being read only
            OpenOptions::new().write(true).open(&output.target)?;
            file.set_permissions(metadata.permissions())?;
        }
        Ok((output, file))
    }

    fn create_directly(target: PathBuf) -> io::Result<(Self, File)> {
        let file = File::create(&target)?;
        Ok((Self { target, temporary: None }, file))
    }

    /// Moves the file into place. It must have been flushed and closed.
    pub fn finish(mut self) -> io::Result<()> {
        if let Some(temporary) = &self.temporary {
            fs::rename(temporary, &self.target)?;
            self.temporary = None;
        }
        Ok(())
    }
}

impl Drop for OutputFile {
    fn drop(&mut self) {
        if let Some(temporary) = &self.temporary {
            let _ = fs::remove_file(temporary);
        }
    }
}
