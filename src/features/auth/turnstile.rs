use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::app::AppState;
use crate::shared::error::ApiError;

pub(crate) const DEFAULT_TURNSTILE_VERIFY_URL: &str =
    "https://challenges.cloudflare.com/turnstile/v0/siteverify";
pub(super) const TURNSTILE_ACTION_LOGIN: &str = "login";
pub(super) const TURNSTILE_ACTION_REGISTER: &str = "register";

const MAX_TURNSTILE_TOKEN_BYTES: usize = 2_048;
const MAX_SITEVERIFY_RESPONSE_BYTES: usize = 16 * 1024;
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
    #[serde(default)]
    hostname: Option<String>,
    #[serde(default, rename = "error-codes")]
    error_codes: Vec<String>,
}

fn normalize_hostname_value(raw: &str) -> Option<String> {
    let normalized = raw
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn normalize_host_header(raw_host: &str) -> Option<String> {
    let trimmed = raw_host.trim();
    if trimmed.is_empty()
        || trimmed.bytes().any(|b| {
            b.is_ascii_whitespace()
                || b.is_ascii_control()
                || matches!(b, b'/' | b'\\' | b'?' | b'#' | b'@')
        })
    {
        return None;
    }
    let parsed = url::Url::parse(&format!("https://{trimmed}")).ok()?;
    parsed.host_str().and_then(normalize_hostname_value)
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

struct VerifyParams<'a> {
    verify_url: &'a str,
    secret: &'a str,
    token: &'a str,
    remote_ip: Option<&'a str>,
    expected_action: &'a str,
    expected_hostname: Option<&'a str>,
    strict_metadata: bool,
    timeout: Duration,
}

pub(super) async fn verify_turnstile_if_enabled(
    state: &AppState,
    raw_token: Option<&str>,
    remote_ip: &str,
    request_host: Option<&str>,
    expected_action: &str,
) -> Result<(), ApiError> {
    let Some(secret) = state.config.turnstile_secret_key.as_deref() else {
        return Ok(());
    };

    let token = validate_raw_token(raw_token)?;
    let sanitized_ip = Some(remote_ip.trim()).filter(|ip| !ip.is_empty() && *ip != "loopback-test");
    let expected_hostname = request_host.and_then(normalize_host_header);

    verify_with_client(
        state.outbound_http_client(true),
        &VerifyParams {
            verify_url: &state.turnstile_verify_url,
            secret,
            token,
            remote_ip: sanitized_ip,
            expected_action,
            expected_hostname: expected_hostname.as_deref(),
            strict_metadata: !state.config.dev,
            timeout: VERIFY_TIMEOUT,
        },
    )
    .await
}

async fn verify_with_client(
    client: &reqwest::Client,
    params: &VerifyParams<'_>,
) -> Result<(), ApiError> {
    let VerifyParams {
        verify_url,
        secret,
        token,
        remote_ip,
        expected_action,
        expected_hostname,
        strict_metadata,
        timeout,
    } = *params;

    let req_body = SiteVerifyRequest {
        secret,
        response: token,
        remoteip: remote_ip,
    };

    let fetch_and_read = async {
        let mut resp = client
            .post(verify_url)
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&req_body)
            .send()
            .await
            .map_err(|err| {
                let safe_err = err.without_url();
                tracing::warn!(
                    error = %safe_err,
                    action = expected_action,
                    "turnstile siteverify request failed (fail-closed)"
                );
                ApiError::captcha_unavailable("人机验证服务暂时不可用，请稍后重试")
            })?;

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

        let mut body_bytes = Vec::with_capacity(512);
        while let Some(chunk) = resp.chunk().await.map_err(|err| {
            let safe_err = err.without_url();
            tracing::warn!(
                error = %safe_err,
                action = expected_action,
                "failed reading turnstile siteverify response stream (fail-closed)"
            );
            ApiError::captcha_unavailable("人机验证响应异常，请稍后重试")
        })? {
            if body_bytes.len().saturating_add(chunk.len()) > MAX_SITEVERIFY_RESPONSE_BYTES {
                tracing::warn!(
                    limit_bytes = MAX_SITEVERIFY_RESPONSE_BYTES,
                    action = expected_action,
                    "turnstile siteverify response exceeded size cap (fail-closed)"
                );
                return Err(ApiError::captcha_unavailable(
                    "人机验证响应异常，请稍后重试",
                ));
            }
            body_bytes.extend_from_slice(&chunk);
        }

        serde_json::from_slice::<SiteVerifyResponse>(&body_bytes).map_err(|err| {
            tracing::warn!(
                error = %err,
                action = expected_action,
                "failed to decode turnstile siteverify payload (fail-closed)"
            );
            ApiError::captcha_unavailable("人机验证响应异常，请稍后重试")
        })
    };

    let parsed = match tokio::time::timeout(timeout, fetch_and_read).await {
        Ok(res) => res?,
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

    let actual_action = parsed
        .action
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let action_valid = if strict_metadata {
        actual_action == Some(expected_action)
    } else {
        actual_action.is_none_or(|a| a == expected_action)
    };
    if !action_valid {
        tracing::warn!(
            expected_action,
            actual_action = actual_action.unwrap_or("<missing>"),
            strict_metadata,
            "turnstile action mismatch rejected"
        );
        return Err(ApiError::captcha_failed("人机验证场景不匹配，请重新验证")
            .with_field("turnstileToken", "验证场景不匹配，请重新完成验证"));
    }

    let actual_host = parsed
        .hostname
        .as_deref()
        .and_then(normalize_hostname_value);
    let host_valid = if strict_metadata {
        match (expected_hostname, actual_host.as_deref()) {
            (Some(exp), Some(act)) => act == exp,
            _ => false,
        }
    } else {
        match (expected_hostname, actual_host.as_deref()) {
            (Some(exp), Some(act)) => act == exp || act == "example.com",
            _ => true,
        }
    };
    if !host_valid {
        tracing::warn!(
            expected_hostname = expected_hostname.unwrap_or("<missing>"),
            actual_hostname = actual_host.as_deref().unwrap_or("<missing>"),
            strict_metadata,
            "turnstile hostname mismatch rejected"
        );
        return Err(
            ApiError::captcha_failed("人机验证来源域名不匹配，请重新验证")
                .with_field("turnstileToken", "验证来源域名不匹配，请重新完成验证"),
        );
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
            &VerifyParams {
                verify_url: &url_ok,
                secret: "sec_test_1",
                token: "tok_ok",
                remote_ip: Some("203.0.113.42"),
                expected_action: TURNSTILE_ACTION_LOGIN,
                expected_hostname: None,
                strict_metadata: false,
                timeout: Duration::from_secs(2),
            },
        )
        .await
        .unwrap();

        // 2. Action mismatch (login token replayed on register) -> CAPTCHA_FAILED
        let err_action = verify_with_client(
            &client,
            &VerifyParams {
                verify_url: &url_ok,
                secret: "sec_test_1",
                token: "tok_ok",
                remote_ip: Some("203.0.113.42"),
                expected_action: TURNSTILE_ACTION_REGISTER,
                expected_hostname: None,
                strict_metadata: false,
                timeout: Duration::from_secs(2),
            },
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
            &VerifyParams {
                verify_url: &url_fail,
                secret: "sec_test_1",
                token: "tok_bad",
                remote_ip: None,
                expected_action: TURNSTILE_ACTION_LOGIN,
                expected_hostname: None,
                strict_metadata: false,
                timeout: Duration::from_secs(2),
            },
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
            &VerifyParams {
                verify_url: &url_500,
                secret: "sec_test_1",
                token: "tok_ok",
                remote_ip: None,
                expected_action: TURNSTILE_ACTION_LOGIN,
                expected_hostname: None,
                strict_metadata: false,
                timeout: Duration::from_secs(2),
            },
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
            &VerifyParams {
                verify_url: &url_slow,
                secret: "sec_test_1",
                token: "tok_ok",
                remote_ip: None,
                expected_action: TURNSTILE_ACTION_LOGIN,
                expected_hostname: None,
                strict_metadata: false,
                timeout: Duration::from_millis(40),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err_timeout.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(err_timeout.code, "CAPTCHA_UNAVAILABLE");
    }

    #[tokio::test]
    async fn verify_with_client_enforces_single_total_timeout_and_bounded_body() {
        let client = crate::shared::ssrf::build_ssrf_safe_http_client(true).unwrap();

        // 1. Split latency (35ms headers + 45ms body = 80ms) must exceed a 55ms total timeout
        let app_split = Router::new().route(
            "/siteverify",
            post(|| async move {
                tokio::time::sleep(Duration::from_millis(35)).await;
                let stream = futures_util::stream::once(async {
                    tokio::time::sleep(Duration::from_millis(45)).await;
                    Ok::<_, std::io::Error>(axum::body::Bytes::from_static(
                        br#"{"success":true,"action":"login"}"#,
                    ))
                });
                axum::response::Response::builder()
                    .status(StatusCode::OK)
                    .header(axum::http::header::CONTENT_TYPE, "application/json")
                    .body(axum::body::Body::from_stream(stream))
                    .unwrap()
            }),
        );
        let listener_split = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_split = listener_split.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener_split, app_split).await;
        });
        let err_split = verify_with_client(
            &client,
            &VerifyParams {
                verify_url: &format!("http://{addr_split}/siteverify"),
                secret: "sec_test_1",
                token: "tok_ok",
                remote_ip: None,
                expected_action: TURNSTILE_ACTION_LOGIN,
                expected_hostname: None,
                strict_metadata: false,
                timeout: Duration::from_millis(55),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err_split.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(err_split.code, "CAPTCHA_UNAVAILABLE");

        // 2. Oversized (> 16 KiB) JSON response must fail-closed with 503 CAPTCHA_UNAVAILABLE
        let big_padding = "x".repeat(24 * 1024);
        let url_huge = spawn_mock_siteverify(move |_| {
            let pad = big_padding.clone();
            async move {
                (
                    StatusCode::OK,
                    Json(json!({ "success": true, "action": "login", "padding": pad })),
                )
            }
        })
        .await;
        let err_huge = verify_with_client(
            &client,
            &VerifyParams {
                verify_url: &url_huge,
                secret: "sec_test_1",
                token: "tok_ok",
                remote_ip: None,
                expected_action: TURNSTILE_ACTION_LOGIN,
                expected_hostname: None,
                strict_metadata: false,
                timeout: Duration::from_secs(2),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err_huge.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(err_huge.code, "CAPTCHA_UNAVAILABLE");

        // 3. Dev mode tolerates Cloudflare dummy response (no action, hostname "example.com"),
        //    whereas strict production mode rejects both missing action and mismatched hostname
        let url_dummy = spawn_mock_siteverify(|_| async move {
            (
                StatusCode::OK,
                Json(json!({ "success": true, "hostname": "example.com" })),
            )
        })
        .await;
        verify_with_client(
            &client,
            &VerifyParams {
                verify_url: &url_dummy,
                secret: "1x0000000000000000000000000000000AA",
                token: "XXXX.DUMMY.TOKEN.XXXX",
                remote_ip: None,
                expected_action: TURNSTILE_ACTION_LOGIN,
                expected_hostname: Some("localhost"),
                strict_metadata: false,
                timeout: Duration::from_secs(2),
            },
        )
        .await
        .unwrap();

        let err_prod_dummy = verify_with_client(
            &client,
            &VerifyParams {
                verify_url: &url_dummy,
                secret: "sec_prod_1",
                token: "tok_no_action",
                remote_ip: None,
                expected_action: TURNSTILE_ACTION_LOGIN,
                expected_hostname: Some("llm.example.com"),
                strict_metadata: true,
                timeout: Duration::from_secs(2),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err_prod_dummy.status, StatusCode::BAD_REQUEST);
        assert_eq!(err_prod_dummy.code, "CAPTCHA_FAILED");
    }
}
