// 统一错误类型
use std::fmt;

pub type Result<T> = std::result::Result<T, RipError>;

#[derive(Debug)]
pub enum RipError {
    /// 常规可展示错误（不打印回溯）
    Msg(String),
    Io(std::io::Error),
    Http(String),
    Parse(String),
    /// 需要建议前缀的安装类错误
    Resolution(String),
    Other(anyhow::Error),
}

impl RipError {
    pub fn msg(s: impl Into<String>) -> Self {
        RipError::Msg(s.into())
    }
}

impl fmt::Display for RipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RipError::Msg(s) => write!(f, "{s}"),
            RipError::Io(e) => write!(f, "{e}"),
            RipError::Http(s) => write!(f, "{s}"),
            RipError::Parse(s) => write!(f, "{s}"),
            RipError::Resolution(s) => write!(f, "{s}"),
            RipError::Other(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RipError {}

impl From<std::io::Error> for RipError {
    fn from(e: std::io::Error) -> Self {
        RipError::Io(e)
    }
}
impl From<anyhow::Error> for RipError {
    fn from(e: anyhow::Error) -> Self {
        RipError::Other(e)
    }
}
impl From<serde_json::Error> for RipError {
    fn from(e: serde_json::Error) -> Self {
        RipError::Parse(e.to_string())
    }
}
impl From<zip::result::ZipError> for RipError {
    fn from(e: zip::result::ZipError) -> Self {
        RipError::Parse(e.to_string())
    }
}
impl From<url::ParseError> for RipError {
    fn from(e: url::ParseError) -> Self {
        RipError::Parse(e.to_string())
    }
}

/// pip 风格的 `ERROR: xxx` 输出
pub fn fail(msg: impl fmt::Display) -> RipError {
    RipError::Msg(format!("ERROR: {msg}"))
}
