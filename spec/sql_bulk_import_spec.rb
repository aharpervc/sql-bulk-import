# frozen_string_literal: true

require 'spec_helper'
require 'debug'

RSpec.describe SQLBulkImport do
  it 'has a version number' do
    # Bundler loads the version itself through the gemspec, so check without it
    script = "require './lib/sql-bulk-import'; print SQLBulkImport::VERSION"
    output, = Bundler.with_unbundled_env { Open3.capture2e(RbConfig.ruby, '-e', script) }

    expect(output).to eq SQLBulkImport::VERSION
  end

  it 'imports/exports to/from a database table' do
    Dir.glob('./spec/fixtures/round_trip/*.csv').each do |import_csv_file_path|
      export_csv_file_path = export_csv_file_path import_csv_file_path
      FileUtils.rm_f export_csv_file_path

      import_table_name = described_class.import_csv_file import_csv_file_path, true
      expect(import_table_name).to eq File.basename(import_csv_file_path, '.csv')

      described_class.export_csv_file import_table_name, export_csv_file_path

      expect(File.exist?(export_csv_file_path)).to be true
      expect(File.read(import_csv_file_path)).to eq File.read(export_csv_file_path)
    ensure
      FileUtils.rm_f export_csv_file_path
    end
  end

  it 'imports/export CSV files safely' do
    Dir.glob('./spec/fixtures/import/*.csv').each do |import_csv_file_path|
      import_table_name = described_class.import_csv_file import_csv_file_path, true
      expected_csv_file_path = expected_csv_file_path "#{import_table_name}.csv"

      export_csv_file_path = export_csv_file_path "#{import_table_name}.csv"
      described_class.export_csv_file import_table_name, export_csv_file_path

      expect(File.exist?(export_csv_file_path)).to be true
      expect(File.read(export_csv_file_path)).to eq(File.read(expected_csv_file_path))
    ensure
      FileUtils.rm_f export_csv_file_path
    end
  end

  it 'raises an error when the import file is empty' do
    expect do
      described_class.import_csv_file './spec/fixtures/empty_file.csv', false
    end.to raise_error(RuntimeError, /No column names found in CSV file/)
  end

  it "raises an error when the import file doesn't exist" do
    expect do
      described_class.import_csv_file './spec/fixtures/does_not_exist.csv', false
    end.to raise_error(RuntimeError, /No such file or directory/)
  end

  ['', '/', '..'].each do |path|
    it "raises an error when the import path has no file name (#{path.inspect})" do
      expect do
        described_class.import_csv_file path, false
      end.to raise_error(RuntimeError, /Import path has no file name/)
    end
  end

  it "raises an error when the database table doesn't exist" do
    expect do
      described_class.export_csv_file 'does_not_exist', './spec/fixtures/actual/does_not_exist.csv'
    end.to raise_error(RuntimeError, /Invalid object name 'does_not_exist'/)
  end

  it 'raises an error when importing to a database table that already exists (`reset = false`)' do
    import_csv_file_path = './spec/fixtures/round_trip/normal.csv'
    described_class.import_csv_file import_csv_file_path, true

    expect do
      described_class.import_csv_file import_csv_file_path, false
    end.to raise_error(RuntimeError, /There is already an object named 'normal' in the database/)
  end

  it 'imports to a database table that already exists (`reset = true`)' do
    import_csv_file_path = './spec/fixtures/round_trip/normal.csv'
    described_class.import_csv_file import_csv_file_path, true

    expect do
      described_class.import_csv_file import_csv_file_path, true
    end.not_to raise_error
  end

  it 'raises an error instead of aborting the process when the Rust code panics' do
    # tiberius panics on column types it does not support, such as sql_variant
    execute_sql 'drop table if exists [unsupported_type]; create table [unsupported_type] ([a] sql_variant)'

    expect do
      described_class.export_csv_file 'unsupported_type', './spec/fixtures/actual/unsupported_type.csv'
    end.to raise_error(RuntimeError, /Internal error/)
  end

  it 'exports tables with brackets in their name' do
    export_path = './spec/fixtures/actual/brackets.csv'
    execute_sql 'drop table if exists [a[b]]c]'
    execute_sql <<~SQL
      create table [a[b]]c] ([x] int);
      insert into [a[b]]c] values (1);
    SQL

    described_class.export_csv_file 'a[b]c', export_path

    expect(File.read(export_path)).to eq "x\n1\n"
  ensure
    FileUtils.rm_f export_path
  end

  it 'imports headers that only differ by case' do
    table_name = import_csv 'header_case.csv', "Name,name,NAME\n1,2,3\n"

    expect(export_csv(table_name)).to eq "Name,name_2,NAME_3\n1,2,3\n"
  end

  it 'raises an error for names SQL Server would not accept' do
    expect { import_csv ' .csv', "a\n1\n" }.to raise_error(RuntimeError, /blank file name/)
    expect { import_csv "#{'a' * 129}.csv", "a\n1\n" }.to raise_error(RuntimeError, /longer than 128 characters/)
    expect { import_csv 'long_header.csv', "#{'a' * 129}\n1\n" }
      .to raise_error(RuntimeError, /longer than 128 characters/)
  end

  describe 'replacing an existing table' do
    before { import_csv 'existing.csv', "a,b\n1,2\n" }

    {
      'a row has the wrong number of fields' => "a,b\n3,4\n5\n",
      'a row is not valid UTF-8' => "a,b\n3,caf\xE9\n".b,
      'there are too many columns' => "#{(1..1025).map { |i| "c#{i}" }.join(',')}\n",
    }.each do |reason, content|
      it "keeps the existing table when #{reason}" do
        expect { import_csv 'existing.csv', content }.to raise_error(RuntimeError)

        expect(export_csv('existing')).to eq "a,b\n1,2\n"
      end
    end

    it 'takes turns when imports to the same table run concurrently' do
      contents = (1..6).map { |i| "a,b\n#{"#{i},#{i}\n" * 500}" }
      contents.map { |content| Thread.new { import_csv 'existing.csv', content } }.each(&:join)

      expect(contents).to include export_csv('existing')
    end
  end

  it 'leaves no table behind when the import fails' do
    execute_sql 'drop table if exists [failed_import]'

    expect { import_csv 'failed_import.csv', "a,b\n1,2\n3\n", reset: false }.to raise_error(RuntimeError)
    expect { import_csv 'failed_import.csv', "a,b\n1,2\n", reset: false }.not_to raise_error
  end

  it 'imports tables and columns named after reserved words' do
    table_name = import_csv 'order.csv', "select,from,c1\n1,2,3\n"

    expect(export_csv(table_name)).to eq "select,from,c1\n1,2,3\n"
  end

  it 'keeps rows in file order' do
    content = "id\n#{(1..50_000).to_a.join("\n")}\n"

    # SQL Server occasionally reuses free space in a way that makes it read the table in a different
    # order than it was inserted, so allow for that. Inserting out of order fails every time.
    in_order = Array.new(3) { export_csv(import_csv('row_order.csv', content)) == content }
    expect(in_order).to include true
  end

  it 'imports the maximum number of columns' do
    content = "#{(1..1024).map { |i| "c#{i}" }.join(',')}\n#{(['1'] * 1024).join(',')}\n"

    expect(export_csv(import_csv('max_columns.csv', content)) == content).to be true
  end

  it 'imports fields longer than tiberius can bulk load at once' do
    content = CSV.generate(row_sep: "\n") do |csv|
      csv << %w[a b c]
      csv << ['before', nil, 'x']
      csv << ['y' * 32_767, 'z' * 32_768, 'short']
      # Characters outside the basic plane take two UTF-16 units, which must not be separated
      csv << [nil, "a#{"\u{1F600}" * 100_000}", (1..200_000).to_a.join(' ')]
      csv << ['after', nil, 'x']
    end

    expect(export_csv(import_csv('long_fields.csv', content)) == content).to be true
  end

  it 'raises an error for long fields when there is no room to split them' do
    content = "#{(1..1023).map { |i| "c#{i}" }.join(',')}\n#{([''] * 1022).join(',')},#{'a' * 32_768}\n"

    expect { import_csv 'long_field_wide.csv', content }.to raise_error(RuntimeError, /Row 1 has a field longer/)
  end

  describe 'interrupting an import' do
    let(:content) { "a,b\n#{"1,2\n" * 300_000}" }

    before { import_csv 'interrupted.csv', "a,b\nold,data\n" }

    def elapsed
      start = Process.clock_gettime Process::CLOCK_MONOTONIC
      yield
      Process.clock_gettime(Process::CLOCK_MONOTONIC) - start
    end

    it 'stops promptly on timeout, keeping the existing table' do
      duration = elapsed do
        expect { Timeout.timeout(0.5) { import_csv 'interrupted.csv', content } }.to raise_error(Timeout::Error)
      end

      expect(duration).to be < 1.5
      expect(export_csv('interrupted')).to eq "a,b\nold,data\n"
    end

    it 'stops promptly when the thread is killed, keeping the existing table' do
      thread = Thread.new { import_csv 'interrupted.csv', content }
      sleep 0.5
      thread.kill

      expect(thread.join(1)).to be thread
      expect(export_csv('interrupted')).to eq "a,b\nold,data\n"
    end

    it 'carries on when a signal handler does not raise' do
      signals = 0
      previous_handler = trap('USR1') { signals += 1 }
      signaller = Thread.new do
        5.times do
          sleep 0.05
          Process.kill 'USR1', Process.pid
        end
      end
      import_csv 'interrupted.csv', content
      signaller.join

      expect(signals).to be_positive
      expect(export_csv('interrupted') == content).to be true
    ensure
      trap 'USR1', previous_handler
    end

    it 'stops promptly on Ctrl-C when no other Ruby threads are left to receive it' do
      previous_handler = trap 'INT', 'DEFAULT' # RSpec's own handler does not raise
      thread = Thread.new do
        sleep 0.5
        Process.kill 'INT', Process.pid
      end

      duration = elapsed { expect { import_csv 'interrupted.csv', content }.to raise_error(Interrupt) }

      thread.join
      expect(duration).to be < 1.5
      expect(export_csv('interrupted')).to eq "a,b\nold,data\n"
    ensure
      trap 'INT', previous_handler
    end

    it 'finishes first when interrupts are deferred' do
      thread = Thread.new do
        Thread.current.report_on_exception = false
        Thread.handle_interrupt(ArgumentError => :never) { import_csv 'interrupted.csv', content }
      end
      sleep 0.5
      thread.raise ArgumentError

      expect { thread.join }.to raise_error(ArgumentError)
      expect(export_csv('interrupted') == content).to be true
    end
  end

  describe 'exporting over an existing file' do
    around do |example|
      Dir.mktmpdir do |dir|
        @dir = dir
        example.run
      end
    end

    let(:path) { File.join(@dir, 'export.csv') }

    before { File.write path, 'previous export' }

    it 'keeps the existing file when the export fails part way' do
      execute_sql 'drop view if exists [failing_view]'
      execute_sql <<~SQL
        create view [failing_view] as
        select 1 / (20000 - n) as x
        from (select top 30000 row_number() over (order by (select 1)) as n from sys.all_columns a, sys.all_columns b) n
      SQL

      expect { described_class.export_csv_file 'failing_view', path }.to raise_error(RuntimeError, /Divide by zero/)
      expect(File.read(path)).to eq 'previous export'
      expect(Dir.children(@dir)).to eq ['export.csv']
    end

    it 'keeps the existing file when interrupted' do
      import_csv 'large_export.csv', "a,b\n#{"1,2\n" * 300_000}"

      expect { Timeout.timeout(0.1) { described_class.export_csv_file 'large_export', path } }
        .to raise_error(Timeout::Error)
      expect(File.read(path)).to eq 'previous export'
      expect(Dir.children(@dir)).to eq ['export.csv']
    end

    it 'keeps symlinks and permissions when it succeeds' do
      import_csv 'small_export.csv', "a\n1\n"
      File.chmod 0o640, path
      link = File.join(@dir, 'link.csv')
      File.symlink path, link

      described_class.export_csv_file 'small_export', link

      expect(File.symlink?(link)).to be true
      expect(File.read(path)).to eq "a\n1\n"
      expect(File.stat(path).mode & 0o777).to eq 0o640
    end
  end

  describe 'exporting column types other than nvarchar' do
    {
      'tinyint' => %w[255 255],
      'smallint' => %w[-32768 -32768],
      'int' => %w[-42 -42],
      'bigint' => %w[9223372036854775807 9223372036854775807],
      'real' => %w[1.5 1.5],
      'float' => %w[-0.1 -0.1],
      'bit' => %w[1 1],
      'decimal(5, 2)' => %w[1.50 1.50],
      'decimal(6, 3)' => %w[-0.050 -0.050],
      'decimal(38, 0)' => %w[-99999999999999999999999999999999999999 -99999999999999999999999999999999999999],
      'money' => %w[-12.34 -12.34],
      'varchar(10)' => %w['abc' abc],
      'uniqueidentifier' => %w['6F9619FF-8B86-D011-B42D-00C04FC964FF' 6F9619FF-8B86-D011-B42D-00C04FC964FF],
      'varbinary(4)' => %w[0x00FF10 0x00FF10],
      'xml' => %w['<a>1</a>' <a>1</a>],
      'date' => %w['0001-01-01' 0001-01-01],
      'time(3)' => %w['23:59:59.007' 23:59:59.007],
      'time(0)' => %w['01:02:03' 01:02:03],
      'datetime' => ["'1899-12-31T23:59:59.997'", '1899-12-31 23:59:59.997'],
      'smalldatetime' => ["'2026-01-02T03:04:00'", '2026-01-02 03:04:00'],
      'datetime2(7)' => ["'9999-12-31T23:59:59.9999999'", '9999-12-31 23:59:59.9999999'],
      'datetimeoffset(2)' => ["'2026-01-01T01:30:00.25+05:30'", '2026-01-01 01:30:00.25 +05:30'],
      'datetimeoffset(0)' => ["'2025-12-31T22:00:00-03:30'", '2025-12-31 22:00:00 -03:30'],
    }.each do |type, (literal, expected)|
      it "exports #{type} values and nulls" do
        export_path = './spec/fixtures/actual/column_type.csv'
        # Drop separately: SQL Server compiles a batch before running any of it, so the insert would
        # be checked against the column type of the previous example's table
        execute_sql 'drop table if exists [column_type]'
        execute_sql <<~SQL
          create table [column_type] ([id] int identity primary key, [value] #{type} null);
          insert into [column_type] ([value]) values (#{literal}), (null);
        SQL

        described_class.export_csv_file 'column_type', export_path

        expect(CSV.read(export_path)).to eq [%w[id value], ['1', expected], ['2', nil]]
      ensure
        FileUtils.rm_f export_path
      end
    end
  end
end
