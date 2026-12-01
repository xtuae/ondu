use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("Tor error: {0}")]
    Tor(#[from] arti_client::Error),
    #[error("Tor configuration error: {0}")]
    Config(#[from] arti_client::config::ConfigBuildError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("engine is not running")]
    NotRunning,
    #[error("engine is already running")]
    AlreadyRunning,
    #[error("{0}")]
    Other(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
