use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::app::AppState;
use crate::shared::error::ApiError;

pub(crate) const DEFAULT_TURNSTILE_VERIFY_URL: &str =
    "https://challenges.cloudflare.com/turnstile/v0/siteverify";
pub(super) const TURNSTILE_ACTION_LOGIN: &str = "login";
pub(super) const TURNSTILE_ACTION_REGISTER: &str = "register";

const MAX_TURNSTILE_TOKEN_BYTES: usize = 2_048;
const VERIFY_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Serialize)]
struct SiteVerifyRequest<'a> {
    secret: &'a str,
    response: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    remoteip: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct SiteVerifyResponse {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    action: Option<String>,
    #[serde(default, rename = "error-codes")]
    error_codes: Vec<String>,
}

fn validate_raw_token(raw_token: Option<&str>) -> Result<&str, ApiError> {
    let trimmed = raw_token.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return Err(ApiError::captcha_required("请先完成人机验证后再提交")
            .with_field("turnstileToken", "请先完成人机验证"));
    }
    if trimmed.len() > MAX_TURNSTILE_TOKEN_BYTES
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(ApiError::captcha_failed("人机验证令牌无效，请重新验证")
            .with_field("turnstileToken", "验证令牌格式无效，请重试"));
    }
    Ok(trimmed)
}

pub(super) async fn verify_turnstile_if_enabled(
    state: &AppState,
    raw_token: Option<&str>,
    remote_ip: &str,
    expected_action: &str,
) -> Result<(), ApiError> {
    let Some(secret) = state.config.turnstile_secret_key.as_deref() else {
        return Ok(());
    };

    let token = validate_raw_token(raw_token)?;
    let sanitized_ip = Some(remote_ip.trim()).filter(|ip| !ip.is_empty() && *ip != "loopback-test");

    verify_with_client(
        state.outbound_http_client(true),
        &state.turnstile_verify_url,
        secret,
        token,
        sanitized_ip,
        expected_action,
        VERIFY_TIMEOUT,
    )
    .await
}

async fn verify_with_client(
    client: &reqwest::Client,
    verify_url: &str,
    secret: &str,
    token: &str,
    remote_ip: Option<&str>,
    expected_action: &str,
    timeout: Duration,
) -> Result<(), ApiError> {
    let req_body = SiteVerifyRequest {
        secret,
        response: token,
        remoteip: remote_ip,
    };

    let fut = client
        .post(verify_url)
        .header(reqwest::header::ACCEPT, "application/json")
        .json(&req_body)
        .send();

    let resp = match tokio::time::timeout(timeout, fut).await {
        Ok(Ok(r)) => r,
        Ok(Err(err)) => {
            let safe_err = err.without_url();
            tracing::warn!(
                error = %safe_err,
                action = expected_action,
                "turnstile siteverify request failed (fail-closed)"
            );
            return Err(ApiError::captcha_unavailable(
                "人机验证服务暂时不可用，请稍后重试",
            ));
        }
        Err(_) => {
            tracing::warn!(
                timeout_ms = timeout.as_millis(),
                action = expected_action,
                "turnstile siteverify timed out (fail-closed)"
            );
            return Err(ApiError::captcha_unavailable(
                "人机验证响应超时，请稍后重试",
            ));
        }
    };

    let status = resp.status();
    if !status.is_success() {
        tracing::warn!(
            status = status.as_u16(),
            action = expected_action,
            "turnstile siteverify returned non-2xx status (fail-closed)"
        );
        return Err(ApiError::captcha_unavailable(
            "人机验证服务暂时不可用，请稍后重试",
        ));
    }

    let parsed: SiteVerifyResponse = match tokio::time::timeout(timeout, resp.json()).await {
        Ok(Ok(body)) => body,
        Ok(Err(err)) => {
            tracing::warn!(
                error = %err,
                action = expected_action,
                "failed to decode turnstile siteverify payload (fail-closed)"
            );
            return Err(ApiError::captcha_unavailable(
                "人机验证响应异常，请稍后重试",
            ));
        }
        Err(_) => {
            tracing::warn!(
                action = expected_action,
                "timed out reading turnstile siteverify response body (fail-closed)"
            );
            return Err(ApiError::captcha_unavailable(
                "人机验证响应超时，请稍后重试",
            ));
        }
    };

    if !parsed.success {
        tracing::info!(
            action = expected_action,
            error_codes = ?parsed.error_codes,
            "turnstile verification rejected"
        );
        return Err(
            ApiError::captcha_failed("人机验证未通过或已过期，请重新验证")
                .with_field("turnstileToken", "人机验证未通过或已过期，请重新完成验证"),
        );
    }

    if let Some(ref actual_action) = parsed.action
        && !actual_action.is_empty()
        && actual_action != expected_action
    {
        tracing::warn!(
            expected_action,
            actual_action = actual_action.as_str(),
            "turnstile action mismatch rejected"
        );
        return Err(ApiError::captcha_failed("人机验证场景不匹配，请重新验证")
            .with_field("turnstileToken", "验证场景不匹配，请重新完成验证"));
    }

    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use axum::routing::post;
    use axum::{Json, Router};
    use serde_json::{Value, json};
    use tokio::net::TcpListener;

    async fn spawn_mock_siteverify<F, Fut>(handler: F) -> String
    where
        F: Fn(Value) -> Fut + Clone + Send + Sync + 'static,
        Fut: std::future::Future<Output = (StatusCode, Json<Value>)> + Send + 'static,
    {
        let app = Router::new().route(
            "/siteverify",
            post(move |Json(payload): Json<Value>| {
                let h = handler.clone();
                async move { h(payload).await }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}/siteverify")
    }

    #[test]
    fn validate_raw_token_rejects_empty_whitespace_and_overlong() {
        let missing = validate_raw_token(None).unwrap_err();
        assert_eq!(missing.code, "CAPTCHA_REQUIRED");
        assert_eq!(missing.status, StatusCode::BAD_REQUEST);

        let blank = validate_raw_token(Some("   ")).unwrap_err();
        assert_eq!(blank.code, "CAPTCHA_REQUIRED");

        let too_long = "a".repeat(MAX_TURNSTILE_TOKEN_BYTES + 1);
        let err_long = validate_raw_token(Some(&too_long)).unwrap_err();
        assert_eq!(err_long.code, "CAPTCHA_FAILED");

        let err_ctrl = validate_raw_token(Some("tok\nen")).unwrap_err();
        assert_eq!(err_ctrl.code, "CAPTCHA_FAILED");

        assert_eq!(
            validate_raw_token(Some("  valid.tok_123  ")).unwrap(),
            "valid.tok_123"
        );
    }

    #[tokio::test]
    async fn verify_with_client_handles_success_action_mismatch_failure_500_and_timeout() {
        let client = crate::shared::ssrf::build_ssrf_safe_http_client(true).unwrap();

        // 1. Success + matching action + remoteip forwarded
        let url_ok = spawn_mock_siteverify(|payload| async move {
            assert_eq!(payload["secret"], "sec_test_1");
            assert_eq!(payload["response"], "tok_ok");
            assert_eq!(payload["remoteip"], "203.0.113.42");
            (
                StatusCode::OK,
                Json(json!({ "success": true, "action": "login" })),
            )
        })
        .await;
        verify_with_client(
            &client,
            &url_ok,
            "sec_test_1",
            "tok_ok",
            Some("203.0.113.42"),
            TURNSTILE_ACTION_LOGIN,
            Duration::from_secs(2),
        )
        .await
        .unwrap();

        // 2. Action mismatch (login token replayed on register) -> CAPTCHA_FAILED
        let err_action = verify_with_client(
            &client,
            &url_ok,
            "sec_test_1",
            "tok_ok",
            Some("203.0.113.42"),
            TURNSTILE_ACTION_REGISTER,
            Duration::from_secs(2),
        )
        .await
        .unwrap_err();
        assert_eq!(err_action.status, StatusCode::BAD_REQUEST);
        assert_eq!(err_action.code, "CAPTCHA_FAILED");

        // 3. Upstream rejects token -> CAPTCHA_FAILED
        let url_fail = spawn_mock_siteverify(|_| async move {
            (
                StatusCode::OK,
                Json(json!({ "success": false, "error-codes": ["timeout-or-duplicate"] })),
            )
        })
        .await;
        let err_fail = verify_with_client(
            &client,
            &url_fail,
            "sec_test_1",
            "tok_bad",
            None,
            TURNSTILE_ACTION_LOGIN,
            Duration::from_secs(2),
        )
        .await
        .unwrap_err();
        assert_eq!(err_fail.status, StatusCode::BAD_REQUEST);
        assert_eq!(err_fail.code, "CAPTCHA_FAILED");

        // 4. Upstream 500 -> Fail-closed 503 CAPTCHA_UNAVAILABLE
        let url_500 = spawn_mock_siteverify(|_| async move {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "boom" })),
            )
        })
        .await;
        let err_500 = verify_with_client(
            &client,
            &url_500,
            "sec_test_1",
            "tok_ok",
            None,
            TURNSTILE_ACTION_LOGIN,
            Duration::from_secs(2),
        )
        .await
        .unwrap_err();
        assert_eq!(err_500.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(err_500.code, "CAPTCHA_UNAVAILABLE");

        // 5. Timeout -> Fail-closed 503 CAPTCHA_UNAVAILABLE
        let url_slow = spawn_mock_siteverify(|_| async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            (StatusCode::OK, Json(json!({ "success": true })))
        })
        .await;
        let err_timeout = verify_with_client(
            &client,
            &url_slow,
            "sec_test_1",
            "tok_ok",
            None,
            TURNSTILE_ACTION_LOGIN,
            Duration::from_millis(40),
        )
        .await
        .unwrap_err();
        assert_eq!(err_timeout.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(err_timeout.code, "CAPTCHA_UNAVAILABLE");
    }
}
