use thiserror::Error;

/// Application-level error. Internal errors are converted to a user-readable
/// `{ code, message, detail, retryable }` shape before crossing the IPC boundary
/// (see `02-技术选型与架构.md` §5.3).
#[derive(Debug, Error)]
pub enum AppError {
    #[error("数据库错误：{0}")]
    Db(#[from] rusqlite::Error),

    #[error("文件系统错误：{0}")]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    Other(String),
}

pub type AppResult<T> = Result<T, AppError>;
