use std::path::PathBuf;

use thiserror::Error;

/// Ошибки ядра. Текст сообщений показывается пользователю как есть.
#[derive(Debug, Error)]
pub enum VynxError {
    #[error("{0}")]
    Message(String),

    #[error("ошибка ввода-вывода: {0}")]
    Io(#[from] std::io::Error),

    #[error("ошибка JSON: {0}")]
    Json(#[from] serde_json::Error),

    #[error("ошибка в конфигурации {path}: {message}")]
    Config { path: PathBuf, message: String },

    #[error("проект не найден: {path}")]
    ProjectNotFound { path: PathBuf },

    #[error("проект не является папкой: {path}")]
    ProjectNotDir { path: PathBuf },

    #[error("запуск не найден: {id}")]
    RunNotFound { id: String },

    #[error("некорректный идентификатор запуска: {id}")]
    InvalidRunId { id: String },
}

impl VynxError {
    pub fn message(text: impl Into<String>) -> Self {
        VynxError::Message(text.into())
    }
}
