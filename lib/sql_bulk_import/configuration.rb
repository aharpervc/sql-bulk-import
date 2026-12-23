# frozen_string_literal: true

module SQLBulkImport
  class ConfigurationError < RuntimeError; end

  # How to connect to the database. Connections are always encrypted.
  class Configuration
    REQUIRED_SETTINGS = %i[host database user password].freeze

    attr_accessor :host, :port, :database, :user, :password,
                  # Path to the certificate (.pem, .crt or .der) of the authority that issued the server's
                  # certificate, if it isn't one the operating system trusts
                  :ca_certificate,
                  # Accepts any server certificate, so doesn't protect against impersonation of the server
                  :trust_server_certificate

    def initialize
      @host = 'localhost'
      @port = 1433
      @trust_server_certificate = false
    end

    def validate!
      missing = REQUIRED_SETTINGS.select { |name| public_send(name).to_s.empty? }
      raise ConfigurationError, "Missing required settings: #{missing.join(', ')}" if missing.any?

      validate_port
      validate_certificate_settings
    end

    # The values passed to the Rust library
    def to_connection_settings
      {
        host: host.to_s,
        port: port_number,
        database: database.to_s,
        user: user.to_s,
        password: password.to_s,
        ca_certificate: ca_certificate&.to_s,
        trust_server_certificate: trust_server_certificate,
      }
    end

    # Keeps the password out of logs and error reports
    def inspect
      settings = to_connection_settings.merge(password: password ? '[FILTERED]' : nil)
      "#<#{self.class} #{settings.map { |name, value| "#{name}=#{value.inspect}" }.join(' ')}>"
    end

    private

    # Allows strings, as settings often come from environment variables
    def port_number
      Integer(port, exception: false)
    end

    def validate_port
      return if port_number&.between?(1, 65_535)

      raise ConfigurationError, "Invalid port: #{port.inspect}"
    end

    def validate_certificate_settings
      # Strict because strings such as "false" would otherwise turn off verification
      unless [true, false].include?(trust_server_certificate)
        raise ConfigurationError, "trust_server_certificate must be true or false: #{trust_server_certificate.inspect}"
      end
      return if ca_certificate.nil?

      raise ConfigurationError, 'Set only one of ca_certificate and trust_server_certificate' if trust_server_certificate
      raise ConfigurationError, "ca_certificate is not a file: #{ca_certificate}" unless File.file?(ca_certificate)
    end
  end

  class << self
    # Yields the settings to change. They only take effect if they are all valid, and don't affect
    # imports and exports that are already running.
    def configure
      configuration = @configuration ? @configuration.dup : Configuration.new
      yield configuration
      configuration.validate!
      @configuration = configuration.freeze
      nil
    end

    def configuration
      @configuration or raise ConfigurationError, 'Connection settings are missing: call SQLBulkImport.configure first'
    end
  end
end
