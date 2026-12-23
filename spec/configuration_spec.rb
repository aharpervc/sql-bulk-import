# frozen_string_literal: true

require 'spec_helper'

RSpec.describe SQLBulkImport::Configuration do
  def configure(settings)
    SQLBulkImport.configure do |config|
      settings.each { |name, value| config.public_send("#{name}=", value) }
    end
  end

  def connect
    import_csv 'configuration.csv', "a\n1\n"
  end

  it 'raises an error when importing or exporting before it is configured' do
    script = <<~RUBY
      require './lib/sql-bulk-import'
      [-> { SQLBulkImport.import_csv_file 'a.csv', true }, -> { SQLBulkImport.export_csv_file 'a', 'a.csv' }].each do |call|
        call.call
      rescue SQLBulkImport::ConfigurationError => e
        puts e.message
      end
    RUBY
    output, = Bundler.with_unbundled_env { Open3.capture2e(RbConfig.ruby, '-e', script) }

    expect(output.lines).to match [/call SQLBulkImport.configure first/] * 2
  end

  it 'verifies the server certificate by default' do
    expect(described_class.new.trust_server_certificate).to be false

    # The test server's certificate is self-signed
    configure trust_server_certificate: false
    expect { connect }.to raise_error(RuntimeError, /certificate/i)
  end

  it 'uses the settings to connect' do
    configure user: 'unknown_user'
    expect { connect }.to raise_error(RuntimeError, /Login failed for user 'unknown_user'/)

    configure user: 'sa', password: 'wrong'
    expect { connect }.to raise_error(RuntimeError, /Login failed for user 'sa'/)

    configure password: 'Testing123@@', database: 'unknown_database'
    expect { connect }.to raise_error(RuntimeError, /unknown_database/)

    configure database: 'test_database', port: 1
    expect { connect }.to raise_error(RuntimeError, /Could not connect to localhost:1:/)

    configure port: '1433', host: '127.0.0.1'
    expect { connect }.not_to raise_error
  end

  {
    'a required setting is missing' => [{ user: nil, password: '' }, /Missing required settings: user, password/],
    'the port is not a number' => [{ port: 'abc' }, /Invalid port: "abc"/],
    'the port is out of range' => [{ port: 65_536 }, /Invalid port: 65536/],
    'the port is missing' => [{ port: nil }, /Invalid port: nil/],
    'trust_server_certificate is a string' => [{ trust_server_certificate: 'false' }, /must be true or false: "false"/],
    'the CA certificate would be ignored' => [{ ca_certificate: __FILE__ }, /only one of/],
    'the CA certificate does not exist' => [
      { ca_certificate: '/missing.pem', trust_server_certificate: false }, %r{not a file: /missing.pem}
    ],
  }.each do |reason, (settings, message)|
    it "raises an error and keeps the previous settings when #{reason}" do
      expect { configure settings.merge(host: 'unused.invalid') }
        .to raise_error(SQLBulkImport::ConfigurationError, message)
      expect { connect }.not_to raise_error
    end
  end

  it 'does not reveal the password when inspected' do
    expect(SQLBulkImport.configuration.inspect).to include('user="sa"', 'password="[FILTERED]"')
    expect(SQLBulkImport.configuration.inspect).not_to include 'Testing123@@'
  end

  it 'can only be changed through configure' do
    expect { SQLBulkImport.configuration.host = 'other' }.to raise_error(FrozenError)
  end
end
