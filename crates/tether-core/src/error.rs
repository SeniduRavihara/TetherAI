use thiserror::Error;

#[derive(Error, Debug)]
pub enum TetherError {
    #[error("{0}")]
    Validation(String),

    #[error("Git error: {0}")]
    Git(String),

    #[error("Sandbox error: {0}")]
    Sandbox(String),

    #[error("{0}")]
    Agent(String),

    #[error("Authentication required for agy")]
    AuthRequired,

    #[error("Configuration error: {0}")]
    Config(String),

    #[error("Job canceled by user")]
    Canceled,

    #[error("Job timed out after {0} seconds")]
    Timeout(u64),

    #[error("Storage error: {0}")]
    Storage(String),

    #[error("Network error: {0}")]
    Network(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, TetherError>;
