use std::fmt;

#[derive(Debug, uniffi::Error)]
#[uniffi(flat_error)]
pub enum VleerError {
    Failed(String),
}

impl fmt::Display for VleerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VleerError::Failed(message) => f.write_str(message),
        }
    }
}

impl From<anyhow::Error> for VleerError {
    fn from(error: anyhow::Error) -> Self {
        VleerError::Failed(format!("{error:#}"))
    }
}

impl From<std::io::Error> for VleerError {
    fn from(error: std::io::Error) -> Self {
        VleerError::Failed(error.to_string())
    }
}
