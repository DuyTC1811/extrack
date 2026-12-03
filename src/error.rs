//! Lỗi API theo RFC 9457 (application/problem+json), có thêm `code` để FE rẽ nhánh.

use serde::Serialize;
use serde_json::{json, Value};
use worker::{console_error, wasm_bindgen::JsValue, Response};

pub type ApiResult<T> = std::result::Result<T, ApiError>;

#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub code: &'static str,
    pub title: String,
    pub extra: Option<Value>,
    pub retry_after: Option<i64>,
}

impl ApiError {
    pub fn new(status: u16, code: &'static str, title: impl Into<String>) -> Self {
        Self { status, code, title: title.into(), extra: None, retry_after: None }
    }

    pub fn with(mut self, extra: Value) -> Self {
        self.extra = Some(extra);
        self
    }

    pub fn unauth() -> Self {
        Self::new(401, "UNAUTHENTICATED", "Chưa đăng nhập hoặc phiên đã hết hạn")
    }

    pub fn internal() -> Self {
        Self::new(500, "INTERNAL", "Lỗi hệ thống, thử lại sau")
    }

    pub fn bad_query(msg: &str) -> Self {
        Self::new(400, "BAD_QUERY", msg)
    }

    /// 422 VALIDATION_FAILED, VD: validation(&[("amount", "Số tiền phải lớn hơn 0")])
    pub fn validation(errors: &[(&str, &str)]) -> Self {
        let list: Vec<Value> = errors.iter().map(|(f, m)| json!({ "field": f, "message": m })).collect();
        Self::new(422, "VALIDATION_FAILED", "Dữ liệu không hợp lệ").with(json!({ "errors": list }))
    }

    pub fn into_response(self) -> worker::Result<Response> {
        let mut body = json!({
            "type": format!("/errors/{}", self.code.to_lowercase().replace('_', "-")),
            "title": self.title,
            "status": self.status,
            "code": self.code,
        });
        if let (Some(Value::Object(extra)), Some(obj)) = (self.extra, body.as_object_mut()) {
            obj.extend(extra);
        }
        let mut resp = Response::from_json(&body)?.with_status(self.status);
        resp.headers_mut().set("Content-Type", "application/problem+json")?;
        if let Some(secs) = self.retry_after {
            resp.headers_mut().set("Retry-After", &secs.to_string())?;
        }
        Ok(resp)
    }
}

impl From<worker::Error> for ApiError {
    fn from(e: worker::Error) -> Self {
        console_error!("{e}");
        Self::internal()
    }
}

impl From<JsValue> for ApiError {
    fn from(e: JsValue) -> Self {
        console_error!("{e:?}");
        Self::internal()
    }
}

/// Router của workers-rs cần worker::Result<Response> → đổi ApiError thành response lỗi.
pub fn respond(r: ApiResult<Response>) -> worker::Result<Response> {
    r.or_else(ApiError::into_response)
}

pub fn json<T: Serialize>(status: u16, body: &T) -> ApiResult<Response> {
    Ok(Response::from_json(body)?.with_status(status))
}

pub fn no_content() -> ApiResult<Response> {
    Ok(Response::empty()?.with_status(204))
}
