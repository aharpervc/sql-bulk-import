use std::error::Error;

use magnus::{RHash, Ruby};
use tiberius::{AuthMethod, Client, Config, EncryptionLevel};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

pub type DatabaseClient = Client<Compat<TcpStream>>;

/// Validated by `SQLBulkImport::Configuration`. Deliberately not `Debug` as it has the password.
pub struct ConnectionSettings {
    host: String,
    port: u16,
    database: String,
    user: String,
    password: String,
    ca_certificate: Option<String>,
    trust_server_certificate: bool,
}

impl ConnectionSettings {
    pub fn from_hash(ruby: &Ruby, hash: RHash) -> Result<Self, magnus::Error> {
        Ok(Self {
            host: hash.fetch(ruby.to_symbol("host"))?,
            port: hash.fetch(ruby.to_symbol("port"))?,
            database: hash.fetch(ruby.to_symbol("database"))?,
            user: hash.fetch(ruby.to_symbol("user"))?,
            password: hash.fetch(ruby.to_symbol("password"))?,
            ca_certificate: hash.fetch(ruby.to_symbol("ca_certificate"))?,
            trust_server_certificate: hash.fetch(ruby.to_symbol("trust_server_certificate"))?,
        })
    }

    pub async fn connect(&self) -> Result<DatabaseClient, Box<dyn Error>> {
        let mut config = Config::new();
        config.host(&self.host);
        config.port(self.port);
        config.database(&self.database);
        config.application_name("sql-bulk-import");
        config.authentication(AuthMethod::sql_server(&self.user, &self.password));
        // Fails before sending the password if the server does not support encryption
        config.encryption(EncryptionLevel::On);
        if self.trust_server_certificate {
            config.trust_cert();
        } else if let Some(path) = &self.ca_certificate {
            config.trust_cert_ca(path);
        }

        let tcp = TcpStream::connect((self.host.as_str(), self.port))
            .await
            .map_err(|e| format!("Could not connect to {}:{}: {e}", self.host, self.port))?;
        tcp.set_nodelay(true)?;

        Ok(Client::connect(config, tcp.compat_write()).await?)
    }
}
