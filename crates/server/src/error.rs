use axum::{Json, http::StatusCode, response::{IntoResponse, Response}};
use purrlor_protocol::{Code, Failure};

pub type Result<T> = std::result::Result<T, Error>;

/// Why something wasn't done, ready to send.
#[derive(Debug)]
pub struct Error(pub Failure);

impl Error {
    pub fn wait(ms: u64) -> Self {
        Self(Failure { wait: Some(ms), ..Code::SlowDown.into() })
    }

    /// Something of ours broke. The log gets the reason and the person gets a reference to it.
    pub fn ours(why: impl std::fmt::Display) -> Self {
        let reference = format!("{:08x}", rand::random::<u32>());
        tracing::error!(reference, "{why}");
        Self(Failure { reference: Some(reference), ..Code::ServerError.into() })
    }
}

impl Error {
    /// Two changes waited for each other, and the database undid this one. Doing it again works.
    pub fn is_clash(&self) -> bool {
        self.0.code == Code::ServerError && self.0.reference.is_none()
    }
}

impl From<Code> for Error {
    fn from(code: Code) -> Self {
        Self(code.into())
    }
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        if error.as_database_error().and_then(|error| error.code()).is_some_and(|code| code == "40P01") {
            tracing::warn!("{error}");
            return Self(Code::ServerError.into());
        }
        Self::ours(error)
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = match self.0.code {
            Code::BadRequest | Code::Unknown => StatusCode::BAD_REQUEST,
            Code::SignedOut => StatusCode::UNAUTHORIZED,
            Code::StepUp | Code::NeedsSecond | Code::Forbidden | Code::BlockedWord => StatusCode::FORBIDDEN,
            Code::NotFound => StatusCode::NOT_FOUND,
            Code::Conflict => StatusCode::CONFLICT,
            Code::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Code::SlowDown => StatusCode::TOO_MANY_REQUESTS,
            Code::HomeOffline => StatusCode::BAD_GATEWAY,
            Code::TooOld => StatusCode::UPGRADE_REQUIRED,
            Code::ServerError => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(self.0)).into_response()
    }
}
