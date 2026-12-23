# frozen_string_literal: true

require 'rspec'
require 'fileutils'
require 'csv'
require 'open3'
require 'timeout'
require 'tmpdir'
require_relative '../lib/sql-bulk-import'

RSpec.configure do |config|
  config.expect_with :rspec do |expectations|
    expectations.include_chain_clauses_in_custom_matcher_descriptions = true
  end

  config.mock_with :rspec do |mocks|
    mocks.verify_partial_doubles = true
  end

  config.shared_context_metadata_behavior = :apply_to_host_groups
  # config.example_status_persistence_file_path = 'spec/examples.txt'
  config.disable_monkey_patching!
  config.default_formatter = 'doc' if config.files_to_run.one?

  config.before { configure_test_database }

  config.order = :random
  Kernel.srand config.seed
end

def configure_test_database
  SQLBulkImport.configure do |config|
    config.host = 'localhost'
    config.port = 1433
    config.database = 'test_database'
    config.user = 'sa'
    config.password = 'Testing123@@'
    config.ca_certificate = nil
    config.trust_server_certificate = true
  end
end

def export_csv_file_path(import_csv_file_path)
  basename = File.basename import_csv_file_path
  "./spec/fixtures/actual/#{basename}"
end

def expected_csv_file_path(import_csv_file_name)
  "./spec/fixtures/expected/#{import_csv_file_name}"
end

def generate_csv_file(column_count, row_count)
  file_path = "./spec/fixtures/generated/c#{column_count}_r#{row_count}.csv"
  FileUtils.mkdir_p(File.dirname(file_path))

  CSV.open(file_path, 'w') do |csv|
    # Write headers
    headers = (1..column_count).map { |i| "col_#{i}" }
    csv << headers

    row_count.times do
      row = Array.new(column_count) { |i| i.even? ? rand(1..1000) : ('a'..'z').to_a.sample(5).join }
      csv << row
    end
  end

  file_path
end

# Runs SQL in the test container, for database objects the gem can't create itself
def execute_sql(sql)
  output, status = Open3.capture2e(
    'docker', 'exec', ENV.fetch('CONTAINER_NAME', 'mssql'), '/opt/mssql-tools18/bin/sqlcmd',
    '-S', 'localhost', '-U', 'sa', '-P', 'Testing123@@', '-C', '-b', '-d', 'test_database', '-Q', sql
  )
  raise "SQL failed: #{output}" unless status.success?
end

# Imports CSV content through a file of the given name, returning the resulting table name
def import_csv(name, content, reset: true)
  Dir.mktmpdir do |dir|
    path = File.join(dir, name)
    File.binwrite path, content
    SQLBulkImport.import_csv_file path, reset
  end
end

# Exports a table and returns the CSV content
def export_csv(table_name)
  Dir.mktmpdir do |dir|
    path = File.join(dir, 'export.csv')
    SQLBulkImport.export_csv_file table_name, path
    File.read path, encoding: 'UTF-8'
  end
end
