use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};

pub(crate) type WebResult<T = Response> = std::result::Result<T, WebError>;

#[derive(serde::Serialize, utoipa::ToSchema)]
pub(crate) struct Problem {
    message: String,
}

#[derive(Debug)]
pub(crate) struct WebError {
    status: StatusCode,
    message: String,
}

impl WebError {
    pub(crate) fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    pub(crate) fn bad(error: impl ToString) -> Self {
        Self::new(StatusCode::BAD_REQUEST, error.to_string())
    }

    pub(crate) fn conflict(error: impl ToString) -> Self {
        Self::new(StatusCode::CONFLICT, error.to_string())
    }

    pub(crate) fn unavailable(error: impl ToString) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, error.to_string())
    }

    pub(crate) fn status(&self) -> StatusCode {
        self.status
    }

    pub(crate) fn into_message(self) -> String {
        self.message
    }
}

impl<E: Into<anyhow::Error>> From<E> for WebError {
    fn from(error: E) -> Self {
        eprintln!("Request failed: {:#}", error.into());
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The request could not be completed.",
        )
    }
}

impl IntoResponse for WebError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(Problem {
                message: self.message,
            }),
        )
            .into_response()
    }
}

pub(crate) fn index_error(error: trakkin_mappings_index::Error) -> WebError {
    match error {
        trakkin_mappings_index::Error::Conflict(_) => {
            WebError::conflict("The corpus changed. Return to Explore to start a new search.")
        }
        _ => error.into(),
    }
}
