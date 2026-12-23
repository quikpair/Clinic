use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use clinicflow_notify::whatsapp::WaError;
use clinicflow_store::StoreError;
use serde_json::json;

/// Every error the API returns: `{"error": {"code": "...", "message": "..."}}` with a matching status.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> ApiError {
        ApiError { status, code, message: message.into() }
    }
    pub fn unauthorized() -> ApiError {
        ApiError::new(StatusCode::UNAUTHORIZED, "unauthenticated", "Please sign in again")
    }
    pub fn forbidden(msg: impl Into<String>) -> ApiError {
        ApiError::new(StatusCode::FORBIDDEN, "forbidden", msg)
    }
    pub fn invalid(msg: impl Into<String>) -> ApiError {
        ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid", msg)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"error": {"code": self.code, "message": self.message}}))).into_response()
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> ApiError {
        match e {
            StoreError::NotFound => ApiError::new(StatusCode::NOT_FOUND, "not_found", "Not found"),
            StoreError::Invalid(m) => ApiError::invalid(m),
            StoreError::Conflict(m) => ApiError::new(StatusCode::CONFLICT, "conflict", m),
            StoreError::Remote(m) => ApiError::new(StatusCode::BAD_GATEWAY, "cloud", m),
            other => {
                tracing::error!(error = %other, "store error");
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "server", "Something went wrong. Please try again.")
            }
        }
    }
}

impl From<WaError> for ApiError {
    fn from(e: WaError) -> ApiError {
        match e {
            WaError::Store(s) => s.into(),
            WaError::Graph(g) => ApiError::new(StatusCode::BAD_GATEWAY, "whatsapp", g.message),
            WaError::Invalid(m) => ApiError::invalid(m),
            WaError::Conflict(m) => ApiError::new(StatusCode::CONFLICT, "conflict", m),
            WaError::Forbidden(m) => ApiError::forbidden(m),
            e @ WaError::Limit(_) => ApiError::new(StatusCode::PAYMENT_REQUIRED, "limit", e.to_string()),
            WaError::BadSignature => ApiError::new(StatusCode::UNAUTHORIZED, "signature", "Signature does not match"),
        }
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
