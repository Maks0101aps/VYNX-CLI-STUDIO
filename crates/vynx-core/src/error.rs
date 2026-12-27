use std::path::PathBuf;

use thiserror::Error;

/// Core errors. Message text is shown to the user as-is.
#[derive(Debug, Error)]
pub enum VynxError {
    #[error("{0}")]
    Message(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("configuration error in {path}: {message}")]
    Config { path: PathBuf, message: String },

    #[error("project not found: {path}")]
    ProjectNotFound { path: PathBuf },

    #[error("project is not a directory: {path}")]
    ProjectNotDir { path: PathBuf },

    #[error("run not found: {id}")]
    RunNotFound { id: String },

    #[error("invalid run ID: {id}")]
    InvalidRunId { id: String },
}

impl VynxError {
    pub fn message(text: impl Into<String>) -> Self {
        VynxError::Message(text.into())
    }
}
