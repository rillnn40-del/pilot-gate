use std::borrow::Cow;
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, Request};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rand::Rng as _;
use serde::{Deserialize, Serialize};
use tower_http::request_id::RequestId;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|dur| i64::try_from(dur.as_millis()).ok())
        .unwrap_or(0)
}

pub fn generate_request_id() -> String {
    let mut buf = [0_u8; 8];
    rand::rng().fill(&mut buf);
    format!("req_{}", hex::encode(buf))
}

tokio::task_local! {
    static CURRENT_REQUEST_ID: String;
}

pub async fn scope_request_id<F>(request_id: String, fut: F) -> F::Output
where
    F: std::future::Future,
{
    CURRENT_REQUEST_ID.scope(request_id, fut).await
}

pub fn current_request_id() -> Option<String> {
    CURRENT_REQUEST_ID
        .try_with(Clone::clone)
        .ok()
        .filter(|id| !id.is_empty())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ApiErrorBody {
    pub code: String,
    pub message: String,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ApiErrorEnvelope {
    pub error: ApiErrorBody,
    pub server_now_ms: i64,
}

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: Cow<'static, str>,
    pub message: String,
    pub request_id: Option<String>,
    pub fields: BTreeMap<String, String>,
    pub retry_after_secs: Option<u64>,
}

impl ApiError {
    pub fn new(
        status: StatusCode,
        code: impl Into<Cow<'static, str>>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
            request_id: None,
            fields: BTreeMap::new(),
            retry_after_secs: None,
        }
    }

    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }

    pub fn with_field(mut self, field: impl Into<String>, reason: impl Into<String>) -> Self {
        self.fields.insert(field.into(), reason.into());
        self
    }

    pub fn with_fields(mut self, fields: BTreeMap<String, String>) -> Self {
        self.fields = fields;
        self
    }

    pub fn invalid_credentials(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "INVALID_CREDENTIALS", message)
    }

    pub fn session_expired(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "SESSION_EXPIRED", message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "FORBIDDEN", message)
    }

    pub fn csrf_origin_mismatch(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "CSRF_ORIGIN_MISMATCH", message)
    }

    pub fn csrf_token_invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "CSRF_TOKEN_INVALID", message)
    }

    pub fn csrf_validation_failed(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "CSRF_VALIDATION_FAILED", message)
    }

    pub fn validation_failed(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "VALIDATION_FAILED", message)
    }

    pub fn ssrf_blocked(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "SSRF_BLOCKED", message)
    }

    pub fn code_invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "CODE_INVALID", message)
    }

    pub fn captcha_required(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "CAPTCHA_REQUIRED", message)
    }

    pub fn captcha_failed(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "CAPTCHA_FAILED", message)
    }

    pub fn captcha_unavailable(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "CAPTCHA_UNAVAILABLE",
            message,
        )
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "NOT_FOUND", message)
    }

    pub fn conflict_already_used(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "CONFLICT_ALREADY_USED", message)
    }

    pub fn conflict_stale_version(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::PRECONDITION_FAILED,
            "CONFLICT_STALE_VERSION",
            message,
        )
    }

    pub fn rate_limited(message: impl Into<String>, retry_after_secs: u64) -> Self {
        let mut err = Self::new(StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED", message);
        err.retry_after_secs = Some(retry_after_secs.max(1));
        err
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", message)
    }

    pub fn upstream_error(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, "UPSTREAM_ERROR", message)
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        tracing::error!(error = %err, "database operation failed");
        Self::internal("internal database error")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let request_id = self
            .request_id
            .filter(|id| !id.is_empty())
            .or_else(current_request_id)
            .unwrap_or_else(generate_request_id);

        let envelope = ApiErrorEnvelope {
            error: ApiErrorBody {
                code: self.code.into_owned(),
                message: self.message,
                request_id,
                fields: self.fields,
            },
            server_now_ms: now_ms(),
        };

        let mut resp = Json(envelope).into_response();
        *resp.status_mut() = self.status;
        let headers = resp.headers_mut();
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
        headers.insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        );
        headers.insert(
            header::HeaderName::from_static("x-robots-tag"),
            HeaderValue::from_static("noindex, nofollow"),
        );
        if let Some(secs) = self.retry_after_secs {
            headers.insert(header::RETRY_AFTER, HeaderValue::from(secs));
        }
        resp
    }
}

pub fn extract_request_id(extensions: &axum::http::Extensions) -> Option<String> {
    extensions
        .get::<RequestId>()
        .and_then(|rid| rid.header_value().to_str().ok())
        .map(String::from)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ApiJson<T>(pub T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    Json<T>: FromRequest<S, Rejection = JsonRejection>,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let req_id = extract_request_id(req.extensions());
        match Json::<T>::from_request(req, state).await {
            Ok(Json(value)) => Ok(Self(value)),
            Err(rejection) => {
                let mut err = ApiError::validation_failed(rejection.body_text());
                if let Some(id) = req_id {
                    err = err.with_request_id(id);
                }
                Err(err)
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpenAiErrorDetail {
    pub message: String,
    #[serde(rename = "type")]
    pub error_type: String,
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpenAiErrorEnvelope {
    pub error: OpenAiErrorDetail,
}

#[derive(Debug, Clone)]
pub struct OpenAiError {
    pub status: StatusCode,
    pub error_type: Cow<'static, str>,
    pub code: Cow<'static, str>,
    pub message: String,
    pub retry_after_secs: Option<u64>,
}

impl OpenAiError {
    pub fn new(
        status: StatusCode,
        error_type: impl Into<Cow<'static, str>>,
        code: impl Into<Cow<'static, str>>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status,
            error_type: error_type.into(),
            code: code.into(),
            message: message.into(),
            retry_after_secs: None,
        }
    }

    pub fn invalid_api_key(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "invalid_api_key",
            "invalid_api_key",
            message,
        )
    }

    pub fn model_not_allowed(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "model_not_allowed",
            "model_not_allowed",
            message,
        )
    }

    pub fn insufficient_quota(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "insufficient_quota",
            "insufficient_quota",
            message,
        )
    }

    pub fn rate_limited(message: impl Into<String>, retry_after_secs: u64) -> Self {
        let mut err = Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_exceeded",
            "rate_limit_exceeded",
            message,
        );
        err.retry_after_secs = Some(retry_after_secs.max(1));
        err
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "invalid_request_error",
            message,
        )
    }

    pub fn upstream_error(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::BAD_GATEWAY,
            "upstream_error",
            "upstream_error",
            message,
        )
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "internal_error",
            message,
        )
    }
}

impl IntoResponse for OpenAiError {
    fn into_response(self) -> Response {
        let envelope = OpenAiErrorEnvelope {
            error: OpenAiErrorDetail {
                message: self.message,
                error_type: self.error_type.into_owned(),
                code: self.code.into_owned(),
            },
        };

        let mut resp = Json(envelope).into_response();
        *resp.status_mut() = self.status;
        let headers = resp.headers_mut();
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
        headers.insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        );
        headers.insert(
            header::HeaderName::from_static("x-robots-tag"),
            HeaderValue::from_static("noindex, nofollow"),
        );
        if let Some(secs) = self.retry_after_secs {
            headers.insert(header::RETRY_AFTER, HeaderValue::from(secs));
        }
        resp
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnthropicErrorDetail {
    #[serde(rename = "type")]
    pub error_type: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnthropicErrorEnvelope {
    #[serde(rename = "type")]
    pub envelope_type: String,
    pub error: AnthropicErrorDetail,
}

#[derive(Debug, Clone)]
pub struct AnthropicError {
    pub status: StatusCode,
    pub error_type: Cow<'static, str>,
    pub message: String,
    pub retry_after_secs: Option<u64>,
}

impl AnthropicError {
    pub fn new(
        status: StatusCode,
        error_type: impl Into<Cow<'static, str>>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status,
            error_type: error_type.into(),
            message: message.into(),
            retry_after_secs: None,
        }
    }

    pub fn invalid_api_key(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "authentication_error", message)
    }

    pub fn permission_error(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "permission_error", message)
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_request_error", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found_error", message)
    }

    pub fn request_too_large(message: impl Into<String>) -> Self {
        Self::new(StatusCode::PAYLOAD_TOO_LARGE, "request_too_large", message)
    }

    pub fn rate_limited(message: impl Into<String>, retry_after_secs: Option<u64>) -> Self {
        let mut err = Self::new(StatusCode::TOO_MANY_REQUESTS, "rate_limit_error", message);
        err.retry_after_secs = retry_after_secs.map(|s| s.max(1));
        err
    }

    pub fn api_error(status: StatusCode, message: impl Into<String>) -> Self {
        Self::new(status, "api_error", message)
    }

    pub fn from_openai_error(err: OpenAiError) -> Self {
        let mapped_type = match err.status {
            StatusCode::UNAUTHORIZED => "authentication_error",
            StatusCode::FORBIDDEN => "permission_error",
            StatusCode::NOT_FOUND => "not_found_error",
            StatusCode::PAYLOAD_TOO_LARGE => "request_too_large",
            StatusCode::TOO_MANY_REQUESTS => "rate_limit_error",
            s if s.is_client_error() => "invalid_request_error",
            _ => "api_error",
        };
        let mut out = Self::new(err.status, mapped_type, err.message);
        out.retry_after_secs = err.retry_after_secs;
        out
    }
}

impl IntoResponse for AnthropicError {
    fn into_response(self) -> Response {
        let envelope = AnthropicErrorEnvelope {
            envelope_type: "error".to_string(),
            error: AnthropicErrorDetail {
                error_type: self.error_type.into_owned(),
                message: self.message,
            },
        };

        let mut resp = Json(envelope).into_response();
        *resp.status_mut() = self.status;
        let headers = resp.headers_mut();
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
        headers.insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        );
        headers.insert(
            header::HeaderName::from_static("x-robots-tag"),
            HeaderValue::from_static("noindex, nofollow"),
        );
        if let Some(secs) = self.retry_after_secs {
            headers.insert(header::RETRY_AFTER, HeaderValue::from(secs));
        }
        resp
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use http_body_util::BodyExt;

    use super::*;

    #[tokio::test]
    async fn api_error_omits_empty_fields_and_populates_server_now_ms() {
        let resp = ApiError::conflict_stale_version("stale version")
            .with_request_id("req_test_123")
            .into_response();
        assert_eq!(resp.status(), StatusCode::PRECONDITION_FAILED);
        assert_eq!(resp.headers().get("cache-control").unwrap(), "no-store");
        assert_eq!(
            resp.headers().get("x-content-type-options").unwrap(),
            "nosniff"
        );

        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["error"]["code"], "CONFLICT_STALE_VERSION");
        assert_eq!(json["error"]["message"], "stale version");
        assert_eq!(json["error"]["requestId"], "req_test_123");
        assert!(json["error"].get("fields").is_none());
        assert!(json["serverNowMs"].as_i64().unwrap() > 1_700_000_000_000);
    }

    #[tokio::test]
    async fn api_error_serializes_field_errors_and_rate_limit_retry_after() {
        let val_resp = ApiError::validation_failed("invalid input")
            .with_field("rpmLimit", "must be between 1 and 10000")
            .into_response();
        assert_eq!(val_resp.status(), StatusCode::BAD_REQUEST);
        let val_bytes = val_resp.into_body().collect().await.unwrap().to_bytes();
        let val_json: serde_json::Value = serde_json::from_slice(&val_bytes).unwrap();
        assert_eq!(
            val_json["error"]["fields"]["rpmLimit"],
            "must be between 1 and 10000"
        );
        assert!(
            val_json["error"]["requestId"]
                .as_str()
                .unwrap()
                .starts_with("req_")
        );

        let rl_resp = ApiError::rate_limited("slow down", 12).into_response();
        assert_eq!(rl_resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(rl_resp.headers().get("retry-after").unwrap(), "12");
    }

    #[tokio::test]
    async fn sqlx_error_converts_without_leaking_sql_internals() {
        let api_err = ApiError::from(sqlx::Error::RowNotFound);
        let resp = api_err.into_response();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["error"]["code"], "INTERNAL_ERROR");
        assert!(
            !json["error"]["message"]
                .as_str()
                .unwrap()
                .contains("RowNotFound")
        );
    }

    #[tokio::test]
    async fn openai_error_matches_data_plane_contract_and_retry_after_rules() {
        let quota_resp =
            OpenAiError::insufficient_quota("Insufficient wallet balance").into_response();
        assert_eq!(quota_resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(quota_resp.headers().get("retry-after").is_none());
        let quota_bytes = quota_resp.into_body().collect().await.unwrap().to_bytes();
        let quota_json: serde_json::Value = serde_json::from_slice(&quota_bytes).unwrap();
        assert_eq!(
            quota_json["error"]["message"],
            "Insufficient wallet balance"
        );
        assert_eq!(quota_json["error"]["type"], "insufficient_quota");
        assert_eq!(quota_json["error"]["code"], "insufficient_quota");

        let rpm_resp = OpenAiError::rate_limited("RPM limit exceeded", 7).into_response();
        assert_eq!(rpm_resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(rpm_resp.headers().get("retry-after").unwrap(), "7");
        let rpm_bytes = rpm_resp.into_body().collect().await.unwrap().to_bytes();
        let rpm_json: serde_json::Value = serde_json::from_slice(&rpm_bytes).unwrap();
        assert_eq!(rpm_json["error"]["type"], "rate_limit_exceeded");
        assert_eq!(rpm_json["error"]["code"], "rate_limit_exceeded");
    }

    #[tokio::test]
    async fn api_error_prefers_explicit_then_task_local_then_generated_request_id() {
        let scoped_resp = scope_request_id("req_scoped_abc".to_string(), async {
            ApiError::not_found("missing route").into_response()
        })
        .await;
        let scoped_bytes = scoped_resp.into_body().collect().await.unwrap().to_bytes();
        let scoped_json: serde_json::Value = serde_json::from_slice(&scoped_bytes).unwrap();
        assert_eq!(scoped_json["error"]["requestId"], "req_scoped_abc");

        let explicit_resp = scope_request_id("req_scoped_abc".to_string(), async {
            ApiError::not_found("missing route")
                .with_request_id("req_explicit_override")
                .into_response()
        })
        .await;
        let explicit_bytes = explicit_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let explicit_json: serde_json::Value = serde_json::from_slice(&explicit_bytes).unwrap();
        assert_eq!(explicit_json["error"]["requestId"], "req_explicit_override");
    }

    #[test]
    fn api_error_outside_tokio_task_local_falls_back_cleanly_without_panicking() {
        assert_eq!(current_request_id(), None);
        let resp = ApiError::not_found("standalone unit call").into_response();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn anthropic_error_envelope_maps_status_and_retry_after() {
        let rl = AnthropicError::from_openai_error(OpenAiError::rate_limited("RPM exceeded", 9))
            .into_response();
        assert_eq!(rl.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(rl.headers().get("retry-after").unwrap(), "9");
        let bytes = rl.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["type"], "error");
        assert_eq!(json["error"]["type"], "rate_limit_error");
        assert_eq!(json["error"]["message"], "RPM exceeded");
    }
}
