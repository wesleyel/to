use std::fmt;
use std::io;
use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, AppError>;

#[derive(Debug)]
pub enum AppError {
    Io(io::Error),
    Json(serde_json::Error),
    InvalidArgs(String),
    TodoNotFound(PathBuf),
    InvalidId { id: usize, len: usize },
    MalformedLine { line: usize, content: String },
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::Json(err) => write!(f, "JSON error: {err}"),
            Self::InvalidArgs(msg) => write!(f, "{msg}"),
            Self::TodoNotFound(start) => write!(
                f,
                "could not find `todo.txt` from {} (run `to add` to create one or pass `-f <path>`)",
                start.display()
            ),
            Self::InvalidId { id, len } => {
                if *len == 0 {
                    write!(f, "task #{id} does not exist (`todo.txt` is empty)")
                } else {
                    write!(f, "task #{id} does not exist (valid IDs: 1..={len})")
                }
            }
            Self::MalformedLine { line, content } => {
                write!(f, "malformed line {line} in todo.txt: `{content}`")
            }
        }
    }
}

impl std::error::Error for AppError {}

impl From<io::Error> for AppError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<serde_json::Error> for AppError {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}
