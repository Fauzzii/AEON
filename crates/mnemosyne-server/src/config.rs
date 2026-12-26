use std::env;

use crate::error::ServerError;

#[derive(Debug, Clone)]
pub struct Config {
    pub database_url: String,
    pub bind_addr: String,
}

impl Config {
    pub fn from_env() -> Result<Self, ServerError> {
        let database_url = env::var("DATABASE_URL")
            .map_err(|_| ServerError::Config("DATABASE_URL must be set".to_owned()))?;

        if database_url.trim().is_empty() {
            return Err(ServerError::Config(
                "DATABASE_URL must not be empty".to_owned(),
            ));
        }

        let bind_addr = env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".to_owned());

        Ok(Self {
            database_url,
            bind_addr,
        })
    }
}
