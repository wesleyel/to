use std::fmt::{self, Display, Formatter};
use std::io;
use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, AppError>;

#[derive(Debug)]
pub enum AppError {
    Io(io::Error),
    InvalidArgs(String),
    TodoNotFound(PathBuf),
    InvalidTargetDir(PathBuf),
    InvalidTaskIndex { index: usize, len: usize },
    MalformedTodoLine { line: usize, content: String },
    NotGitRepository(PathBuf),
    GitCommandFailed(String),
    CommandFailed(String),
    EmptyTask,
}

impl Display for AppError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::InvalidArgs(message) => write!(f, "{message}"),
            Self::TodoNotFound(path) => write!(
                f,
                "no `TODO.md` (or `.to` pointer) found from {} upward; run `to init [dir]` or pass `-C <dir>`",
                path.display()
            ),
            Self::InvalidTargetDir(path) => write!(
                f,
                "target directory does not exist or is not a directory: {}",
                path.display()
            ),
            Self::InvalidTaskIndex { index, len } => {
                write!(
                    f,
                    "task {index} is out of range; expected a number between 1 and {len}"
                )
            }
            Self::MalformedTodoLine { line, content } => write!(
                f,
                "invalid `TODO.md` format on line {line}: `{content}`"
            ),
            Self::NotGitRepository(path) => write!(
                f,
                "{} is not inside a git repository; `to scan` only works on git-tracked files",
                path.display()
            ),
            Self::GitCommandFailed(message) => write!(f, "{message}"),
            Self::CommandFailed(message) => write!(f, "{message}"),
            Self::EmptyTask => write!(f, "task text cannot be empty"),
        }
    }
}

impl std::error::Error for AppError {}

impl From<io::Error> for AppError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}
