```
   _____  ____  _      ____        _ _    _____                            _
  / ____|/ __ \| |    |  _ \      | | |  |_   _|                          | |
 | (___ | |  | | |    | |_) |_   _| | | __ | |  _ __ ___  _ __   ___  _ __| |_
  \___ \| |  | | |    |  _ <| | | | | |/ / | | | '_ ` _ \| '_ \ / _ \| '__| __|
  ____) | |__| | |____| |_) | |_| | |   < _| |_| | | | | | |_) | (_) | |  | |_
 |_____/ \___\_\______|____/ \__,_|_|_|\_\_____|_| |_| |_| .__/ \___/|_|   \__|
                                                         | |
                                                         |_|
```

A Ruby gem to bulk import CSV files to database tables

### Requirements

- Ruby 3.3, 3.4 or 4.0. Older versions no longer receive security updates and are not supported.
- SQL Server 2016 or later, or 2017 for files with very long fields (see below).

### Usage

```ruby
require 'sql-bulk-import'

SQLBulkImport.configure do |config|
  config.host = 'db.example.com'             # Default: localhost
  config.port = 1433                         # Default: 1433
  config.database = 'my_database'
  config.user = ENV.fetch('DB_USER')
  config.password = ENV.fetch('DB_PASSWORD')
end

# Creates a table named after the file and returns its name, here "students".
# Pass true to replace an existing table, or false to raise an error if there is one.
table_name = SQLBulkImport.import_csv_file('path/to/students.csv', true)

SQLBulkImport.export_csv_file(table_name, 'path/to/export.csv')
```

Connections are always encrypted, and the server's certificate must be valid for `host`. If it was not issued by an authority the operating system trusts, set one of:

- `config.ca_certificate`: path to the `.pem`, `.crt` or `.der` file of the authority that issued it, containing a single certificate.
- `config.trust_server_certificate = true`: accept any certificate. This doesn't protect against another server impersonating yours, so only use it for local development.

Good to know:

- Characters other than ASCII letters and digits in table and column names become underscores, so `a-b.csv` and `a_b.csv` import to the same table.
- All columns are `nvarchar(max)`, and empty fields are imported as null.
- Rows are inserted in file order, but SQL Server doesn't guarantee to return them in that order. If it matters, include a column to sort by.
- An import either completes or leaves the database as it was, including when it is interrupted by a timeout or Ctrl-C. If the interrupt arrives just as the import is being committed, it can still raise after the import has succeeded.
- Imports are staged in `tempdb`, which needs enough space for the data.
- Files with fields longer than 32,767 characters need SQL Server 2017 or later, and at most 1,022 columns.
- Errors are raised as `RuntimeError`, or its subclass `SQLBulkImport::ConfigurationError` for invalid settings.

### Development

Prerequisites:

1. [Ruby](https://github.com/rbenv/rbenv?tab=readme-ov-file#installation)
2. [Rust](https://rustup.rs) 1.85 or later
3. libclang, to generate the Ruby bindings: `sudo apt install libclang-dev` on Ubuntu, or `xcode-select --install` on macOS
4. [Docker](https://docs.docker.com/desktop)

Run these commands to get started:

1. `git clone git@github.com:aharpervc/sql-bulk-import.git`
2. `cd sql-bulk-import`
3. `docker compose up -d` & wait for the test container to become healthy
4. `./setup-database.sh` to create the test database
5. `bundle exec rake compile` to compile the Rust code for your current system
6. `bundle exec rspec`

If the tests run successfully, your environment is prepared for development.

Making changes inner Rust library needs to be compiled prior to running the Ruby code, including tests.

### Testing

- `bundle exec rspec` for normal tests
- `bundle exec rspec --tag benchmark` for benchmarks

There's two forms of automatic tests:

1. Files added to the `spec/fixtures/round_trip` folder will be tested automatically by importing them, then exporting that database table back to a CSV file and confirming the exported file matches the original import file.
2. Files added to the `spec/fixtures/import` folder will be tested automatically by importing them, then exporting that database table back to a CSV file and confirming the exported file matches a second fixture file of the same name in `spec/fixtures/expected`.

### Publishing a release

1. `bundle exec rake-compiler-dock rake cross native gem`
