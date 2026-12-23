mod csv_value;

use std::{
    any::Any,
    collections::HashSet,
    error::Error,
    fs::File,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
};

use csv::Reader;
use lucchetto::without_gvl;
use magnus::{define_module, function, prelude::*};
use tiberius::{Client, ColumnData, Config, TokenRow};
use tokio::net::TcpStream;
use tokio_util::compat::Compat;

const DEFAULT_PORT: &str = "1433";
const MAX_IDENTIFIER_LENGTH: usize = 128;
const MAX_COLUMNS: usize = 1024;
const STAGING_TABLE: &str = "#sql_bulk_import";

type DatabaseClient = Client<Compat<TcpStream>>;

async fn create_database_connection() -> Result<DatabaseClient, Box<dyn Error>> {
    let mut config = Config::new();
    config.host("localhost");
    config.port(DEFAULT_PORT.parse::<u16>()?);
    config.database("test_database");
    config.authentication(tiberius::AuthMethod::sql_server("sa", "Testing123@@"));
    config.encryption(tiberius::EncryptionLevel::On);
    config.trust_cert();

    let tcp = TcpStream::connect(config.get_addr()).await?;
    tcp.set_nodelay(true)?;

    let client = Client::connect(config, <TcpStream as tokio_util::compat::TokioAsyncWriteCompatExt>::compat_write(tcp)).await?;
    Ok(client)
}

fn import_csv_file_blocking(path: String, reset_table: bool) -> Result<String, Box<dyn Error>> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        import_csv_file(path, reset_table).await
    })
}

async fn import_csv_file(path: String, reset_table: bool) -> Result<String, Box<dyn Error>> {
    let file_stem = Path::new(&path)
        .file_stem()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("Import path has no file name: {path:?}"))?;
    let safe_table_name = replace_invalid_chars(file_stem);

    if safe_table_name.is_empty() {
        return Err(format!("Import path has a blank file name: {path:?}").into());
    }
    check_identifier_length(&safe_table_name)?;

    let mut csv_reader = Reader::from_path(&path)?;
    let column_names = column_names(csv_reader.headers()?)?;
    let mut client = create_database_connection().await?;

    if !reset_table {
        check_table_does_not_exist(&mut client, &safe_table_name).await?;
    }
    load_staging_table(&mut client, &mut csv_reader, column_names.len()).await?;
    create_table_from_staging(&mut client, &safe_table_name, &column_names, reset_table).await?;
    execute(&mut client, "commit transaction").await?;

    Ok(safe_table_name)
}

/// Runs statements to completion, so that errors from any of them are reported
async fn execute(client: &mut DatabaseClient, sql: &str) -> Result<(), Box<dyn Error>> {
    client.simple_query(sql).await?.into_results().await?;
    Ok(())
}

/// Fails early, rather than after loading all the data. Creating the table checks this again.
async fn check_table_does_not_exist(client: &mut DatabaseClient, table_name: &str) -> Result<(), Box<dyn Error>> {
    execute(client, &format!(
        "if object_id(N'[{table_name}]') is not null
            raiserror(N'There is already an object named ''%s'' in the database.', 16, 1, N'{table_name}')"
    )).await
}

/// Loads the CSV records into a temporary table.
///
/// SQL Server drops the table when the connection ends for any reason, so failures leave nothing
/// behind. Its columns have placeholder names because tiberius does not quote column names, which
/// fails for reserved words.
async fn load_staging_table(
    client: &mut DatabaseClient,
    csv_reader: &mut Reader<File>,
    column_count: usize,
) -> Result<(), Box<dyn Error>> {
    let numbered = has_row_numbers(column_count);
    let row_number = numbered.then(|| "row_number bigint not null primary key".to_string());
    let column_definitions: Vec<String> = row_number
        .into_iter()
        .chain((1..=column_count).map(|i| format!("c{i} nvarchar(max) collate database_default null")))
        .collect();
    execute(client, &format!("create table {STAGING_TABLE} ({})", column_definitions.join(", "))).await?;

    let mut bulk_insert = client.bulk_insert(STAGING_TABLE).await?;
    for (row_number, result) in (1i64..).zip(csv_reader.records()) {
        let record = result?;
        let mut token_row = TokenRow::new();
        if numbered {
            token_row.push(ColumnData::I64(Some(row_number)));
        }
        for field in &record {
            if field.is_empty() {
                token_row.push(ColumnData::String(None));
                continue;
            }
            token_row.push(ColumnData::String(Some(field.to_string().into())));
        }
        bulk_insert.send(token_row).await?;
    }
    bulk_insert.finalize().await?;

    Ok(())
}

/// Whether the staging table has room for an extra column to keep the rows in file order. SQL Server
/// may otherwise return them in any order, as tempdb usually spreads them over several files.
fn has_row_numbers(column_count: usize) -> bool {
    column_count < MAX_COLUMNS
}

/// Creates the final table, replacing any existing one, in a transaction left open for the caller
/// to commit. Until then the existing table is unaffected by any failure.
async fn create_table_from_staging(
    client: &mut DatabaseClient,
    table_name: &str,
    column_names: &[String],
    reset_table: bool,
) -> Result<(), Box<dyn Error>> {
    let columns: Vec<String> = column_names
        .iter()
        .enumerate()
        .map(|(i, name)| format!("c{} as [{name}]", i + 1))
        .collect();
    let columns = columns.join(", ");
    let drop_table = if reset_table {
        format!("drop table if exists [{table_name}];")
    } else {
        String::new()
    };

    let order_by = if has_row_numbers(column_names.len()) { "order by row_number" } else { "" };

    // The lock makes concurrent imports to the same table take turns, instead of conflicting
    // between dropping and creating it.
    //
    // SQL Server ignores `order by` when inserting unless it affects which rows are selected, so
    // the `top` is needed to keep the rows in file order.
    execute(client, &format!(
        "set xact_abort on;
        begin transaction;
        declare @lock int;
        exec @lock = sp_getapplock @Resource = N'sql-bulk-import:{table_name}', @LockMode = 'Exclusive';
        if @lock < 0 throw 50000, 'Could not get a lock to create the table', 1;
        {drop_table}
        select top ({}) {columns} into [{table_name}] from {STAGING_TABLE} {order_by} option (maxdop 1);",
        i64::MAX
    )).await
}

fn export_csv_file_blocking(table_name: String, file_path: String) -> Result<(), Box<dyn Error>> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        export_csv_file(table_name, file_path).await
    })
}

async fn export_csv_file(table_name: String, file_path: String) -> Result<(), Box<dyn Error>> {
    if table_name.is_empty() {
        return Err("Missing required parameter value: table_name".into());
    }
    if file_path.is_empty() {
        return Err("Missing required parameter value: file_path".into());
    }

    let mut client = create_database_connection().await?;

    // Only the closing bracket needs escaping within a bracketed identifier
    let safe_table_name = table_name.replace("]", "]]");
    let mut query_results = client.simple_query(&format!("select * from [{}]", safe_table_name)).await?;

    let columns = query_results.columns().await?.ok_or("Failed to retrieve columns from the query result")?;
    let csv_headers: Vec<String> = columns.iter().map(|col| col.name().to_string()).collect();

    let mut writer = csv::Writer::from_path(file_path)?;
    writer.write_record(&csv_headers)?;

    let mut row_stream = query_results.into_row_stream();
    while let Some(row) = futures_util::stream::TryStreamExt::try_next(&mut row_stream).await? {
        let record: Vec<String> = row
            .into_iter()
            .map(csv_value::to_csv_value)
            .collect::<Result<_, _>>()?;
        writer.write_record(&record)?;
    }

    writer.flush()?;
    Ok(())
}

/// Turns CSV headers into valid column names, which SQL Server compares case insensitively by
/// default.
fn column_names(headers: &csv::StringRecord) -> Result<Vec<String>, Box<dyn Error>> {
    if headers.is_empty() {
        return Err("No column names found in CSV file".into());
    }

    let mut used_names = HashSet::new();
    let mut column_names = vec![];

    for (i, header) in headers.iter().enumerate() {
        let mut safe_name = replace_invalid_chars(header);
        if safe_name.is_empty() {
            safe_name = format!("column_{}", i + 1);
        }

        let mut unique_name = safe_name.clone();
        let mut counter = i;
        while !used_names.insert(unique_name.to_ascii_lowercase()) {
            unique_name = format!("{}_{}", safe_name, counter + 1);
            counter += 1;
        }

        check_identifier_length(&unique_name)?;
        column_names.push(unique_name);
    }

    Ok(column_names)
}

fn check_identifier_length(name: &str) -> Result<(), Box<dyn Error>> {
    if name.len() > MAX_IDENTIFIER_LENGTH {
        return Err(format!("Name is longer than {MAX_IDENTIFIER_LENGTH} characters: {name}").into());
    }
    Ok(())
}

fn replace_invalid_chars(name: &str) -> String {
    // todo: check for reserved keywords
    let safe_name = name.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric()  {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();

    // if the first character is a number, prefix with an underscore
    if safe_name.chars().next().is_some_and(|c| c.is_numeric()) {
        format!("_{}", safe_name)
    } else {
        safe_name.to_string()
    }
}

// Code running without the GVL is called through an `extern "C"` function, which a panic can't
// unwind through: it would abort the whole Ruby process. Convert panics to errors before that.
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

#[without_gvl]
fn import_csv_file_without_gvl(path: String, reset_table: i32) -> String {
    match catch_panic(|| import_csv_file_blocking(path, reset_table != 0)) {
        Ok(table_name) => table_name,
        Err(e) => format!("ERROR: {e}"),
    }
}

#[without_gvl]
fn export_csv_file_without_gvl(table_name: String, file_path: String) -> String {
    match catch_panic(|| export_csv_file_blocking(table_name, file_path)) {
        Ok(()) => "SUCCESS".to_string(),
        Err(e) => format!("ERROR: {e}"),
    }
}

fn ruby_import_csv_file(path: String, reset_table: bool) -> Result<String, magnus::Error> {
    let result = import_csv_file_without_gvl(path, if reset_table { 1 } else { 0 });
    if result.starts_with("ERROR: ") {
        Err(magnus::Error::new(magnus::exception::runtime_error(), result.strip_prefix("ERROR: ").unwrap().to_string()))
    } else {
        Ok(result)
    }
}

fn ruby_export_csv_file(table_name: String, file_path: String) -> Result<(), magnus::Error> {
    let result = export_csv_file_without_gvl(table_name, file_path);
    if result.starts_with("ERROR: ") {
        Err(magnus::Error::new(magnus::exception::runtime_error(), result.strip_prefix("ERROR: ").unwrap().to_string()))
    } else {
        Ok(())
    }
}

#[magnus::init]
fn init() -> Result<(), magnus::Error> {
    let module = define_module("SQLBulkImport")?;
    module.define_singleton_method("import_csv_file", function!(ruby_import_csv_file, 2))?;
    module.define_singleton_method("export_csv_file", function!(ruby_export_csv_file, 2))?;
    Ok(())
}
