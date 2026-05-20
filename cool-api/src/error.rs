use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Session load error: {0}")]
    SessionLoad(String),

    #[error("Session save error: {0}")]
    SessionSave(String),

    #[error("Authentication error: {0}")]
    Auth(String),

    #[error("Session expired, please run `cool login`")]
    SessionExpired,

    #[error("No credentials found at {0}")]
    NoCredentials(String),

    #[error("Password command failed: {0}")]
    PasswordCmd(String),

    #[error("Upload error: {0}")]
    Upload(String),

    #[error("Download error: {0}")]
    Download(String),

    #[error("IO error: {0}")]
    Io(String),
}

impl Error {
    /// HTTP status carried by this error, if it came from a non-2xx response
    /// (`reqwest`'s `error_for_status`). `None` for non-HTTP variants.
    pub fn http_status(&self) -> Option<reqwest::StatusCode> {
        match self {
            Error::Http(e) => e.status(),
            _ => None,
        }
    }

    /// True when this is an HTTP 404. Canvas uses 404 both for genuinely
    /// missing resources and for endpoints disabled on a course (e.g. the
    /// Pages tab) or hidden by privilege — callers decide which.
    pub fn is_not_found(&self) -> bool {
        self.http_status() == Some(reqwest::StatusCode::NOT_FOUND)
    }
}
