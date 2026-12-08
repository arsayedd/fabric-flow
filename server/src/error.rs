use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

/// كل خطأ بيرجع JSON فيه رسالة بالعربي تتعرض للمستخدم زي ما هي.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
    pub body: Option<serde_json::Value>,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into(), body: None }
    }
    pub fn bad(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "لازم تدخل بحسابك.")
    }
    pub fn forbidden() -> Self {
        Self::new(StatusCode::FORBIDDEN, "مالكش صلاحية على المصنع ده.")
    }
    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "مش موجود.")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = self.body.unwrap_or_else(|| json!({}));
        if let Some(obj) = body.as_object_mut() {
            obj.insert("error".into(), json!(self.message));
        }
        (self.status, Json(body)).into_response()
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        tracing::error!("db: {e}");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "حصلت مشكلة في السيرفر — جرّب تاني.")
    }
}
