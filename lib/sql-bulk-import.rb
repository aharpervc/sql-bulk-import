# frozen_string_literal: true

require_relative 'sql_bulk_import/version'
require_relative 'sql_bulk_import/configuration'
require_relative 'sql-bulk-import/sql_bulk_import_rs'

module SQLBulkImport
  class << self
    # Imports a CSV file to a table named after it, and returns the table's name
    def import_csv_file(path, reset_table)
      native_import_csv_file path, reset_table, configuration.to_connection_settings
    end

    # Exports a table to a CSV file, replacing any existing one
    def export_csv_file(table_name, path)
      native_export_csv_file table_name, path, configuration.to_connection_settings
    end

    private :native_import_csv_file, :native_export_csv_file
  end
end
