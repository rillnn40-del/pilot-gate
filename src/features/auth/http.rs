use axum::body::Body;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{Extensions, HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use serde::{Deserialize, Serialize};

use super::domain::{
    MAX_PASSWORD_CHARS, UserRole, UserStatus, normalize_and_validate_email, normalize_invite_code,
    utc_day_start_ms, validate_display_name, validate_new_password, validate_password_length,
    verify_csrf_token, verify_same_origin,
};
use super::limiter::{LOGIN_ACCOUNT_RPM, LOGIN_IP_RPM, REGISTER_IP_RPM, extract_client_ip_key};
use super::repo::{self, SESSION_COOKIE_MAX_AGE_SECS, SESSION_COOKIE_NAME};
use super::turnstile::{
    TURNSTILE_ACTION_LOGIN, TURNSTILE_ACTION_REGISTER, verify_turnstile_if_enabled,
};
use crate::app::AppState;
use crate::features::channels::{self, AvailableModelDto};
use crate::features::keys;
use crate::features::observability;
use crate::shared::config::AppConfig;
use crate::shared::crypto;
use crate::shared::error::{ApiError, ApiJson, extract_request_id, now_ms};

#[derive(Debug, Clone)]
pub struct AuthUser {
    pub session_id: String,
    pub user_id: String,
    pub email: String,
    pub display_name: String,
    pub role: UserRole,
    pub balance_nano_usd: i64,
    pub csrf_token: String,
}

#[derive(Debug, Clone)]
pub struct AdminUser(pub AuthUser);

#[derive(Debug)]
pub struct AuthRejection {
    pub error: ApiError,
    pub clear_cookie: Option<HeaderValue>,
}

impl IntoResponse for AuthRejection {
    fn into_response(self) -> Response {
        let mut resp = self.error.into_response();
        if let Some(cookie_val) = self.clear_cookie {
            resp.headers_mut().append(header::SET_COOKIE, cookie_val);
        }
        resp
    }
}

fn attach_req_id(mut err: ApiError, req_id: Option<String>) -> ApiError {
    if let Some(id) = req_id {
        err = err.with_request_id(id);
    }
    err
}

fn build_session_cookie(config: &AppConfig, raw_token: &str) -> Result<HeaderValue, ApiError> {
    let base = Cookie::build((SESSION_COOKIE_NAME, raw_token))
        .http_only(true)
        .same_site(SameSite::Lax)
        .path(config.admin_path.clone())
        .secure(config.cookie_secure)
        .build();
    let rendered = format!("{base}; Max-Age={SESSION_COOKIE_MAX_AGE_SECS}");
    HeaderValue::from_str(&rendered)
        .map_err(|_| ApiError::internal("failed to encode session Set-Cookie header"))
}

fn build_clear_session_cookie(config: &AppConfig) -> Option<HeaderValue> {
    let base = Cookie::build((SESSION_COOKIE_NAME, ""))
        .http_only(true)
        .same_site(SameSite::Lax)
        .path(config.admin_path.clone())
        .secure(config.cookie_secure)
        .build();
    let rendered = format!("{base}; Max-Age=0");
    HeaderValue::from_str(&rendered).ok()
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AuthRejection;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let req_id = extract_request_id(&parts.extensions);

        // Enforce Origin == Host precheck on all mutating requests before touching DB
        if let Err(csrf_err) = verify_csrf_headers(&parts.method, &parts.headers, None) {
            return Err(AuthRejection {
                error: attach_req_id(csrf_err, req_id),
                clear_cookie: None,
            });
        }

        let jar = CookieJar::from_headers(&parts.headers);
        let Some(raw_token) = jar
            .get(SESSION_COOKIE_NAME)
            .map(|c| c.value().trim())
            .filter(|v| !v.is_empty())
        else {
            return Err(AuthRejection {
                error: attach_req_id(ApiError::session_expired("authentication required"), req_id),
                clear_cookie: build_clear_session_cookie(&state.config),
            });
        };

        let maybe_principal = repo::find_session_principal(&state.db.reader, raw_token)
            .await
            .map_err(|err| AuthRejection {
                error: attach_req_id(err, req_id.clone()),
                clear_cookie: None,
            })?;

        let Some(principal) = maybe_principal else {
            return Err(AuthRejection {
                error: attach_req_id(
                    ApiError::session_expired("session is invalid or has expired"),
                    req_id,
                ),
                clear_cookie: build_clear_session_cookie(&state.config),
            });
        };

        let now = now_ms();
        if principal.expires_at_ms <= now || principal.status != UserStatus::Active {
            return Err(AuthRejection {
                error: attach_req_id(
                    ApiError::session_expired("session has expired or account is disabled"),
                    req_id,
                ),
                clear_cookie: build_clear_session_cookie(&state.config),
            });
        }

        // Enforce X-CSRF-Token constant-time equality on all authenticated write operations
        if let Err(csrf_err) =
            verify_csrf_headers(&parts.method, &parts.headers, Some(&principal.csrf_token))
        {
            return Err(AuthRejection {
                error: attach_req_id(csrf_err, req_id),
                clear_cookie: None,
            });
        }

        Ok(Self {
            session_id: principal.session_id,
            user_id: principal.user_id,
            email: principal.email,
            display_name: principal.display_name,
            role: principal.role,
            balance_nano_usd: principal.balance_nano_usd,
            csrf_token: principal.csrf_token,
        })
    }
}

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = AuthRejection;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let req_id = extract_request_id(&parts.extensions);
        let auth_user = AuthUser::from_request_parts(parts, state).await?;
        if auth_user.role != UserRole::Admin {
            return Err(AuthRejection {
                error: attach_req_id(ApiError::forbidden("administrator role required"), req_id),
                clear_cookie: None,
            });
        }
        Ok(Self(auth_user))
    }
}

pub fn verify_csrf_headers(
    method: &Method,
    headers: &HeaderMap,
    expected_csrf_token: Option<&str>,
) -> Result<(), ApiError> {
    if !matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        return Ok(());
    }

    let origin = extract_single_header(headers, header::ORIGIN)?;
    let referer = extract_single_header(headers, header::REFERER)?;
    let host = extract_single_header(headers, header::HOST)?;
    verify_same_origin(origin, referer, host)?;

    if let Some(expected) = expected_csrf_token {
        let provided =
            extract_single_header(headers, header::HeaderName::from_static("x-csrf-token"))?;
        verify_csrf_token(provided, expected)?;
    }

    Ok(())
}

fn extract_single_header(
    headers: &HeaderMap,
    name: header::HeaderName,
) -> Result<Option<&str>, ApiError> {
    let mut iter = headers.get_all(&name).iter();
    let Some(first) = iter.next() else {
        return Ok(None);
    };
    if iter.next().is_some() {
        return Err(ApiError::csrf_validation_failed(
            "duplicate security header is not allowed",
        ));
    }
    let val = first
        .to_str()
        .map_err(|_| ApiError::csrf_validation_failed("invalid security header encoding"))?;
    Ok(Some(val))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginRequest {
    email: String,
    password: String,
    #[serde(default)]
    turnstile_token: Option<String>,
}

impl std::fmt::Debug for LoginRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginRequest")
            .field("email", &self.email)
            .field("password", &"[REDACTED]")
            .field(
                "turnstile_token",
                &self.turnstile_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterRequest {
    email: String,
    display_name: String,
    password: String,
    invite_code: String,
    #[serde(default)]
    turnstile_token: Option<String>,
}

impl std::fmt::Debug for RegisterRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegisterRequest")
            .field("email", &self.email)
            .field("display_name", &self.display_name)
            .field("password", &"[REDACTED]")
            .field("invite_code", &self.invite_code)
            .field(
                "turnstile_token",
                &self.turnstile_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct BootstrapSessionDto {
    user_id: String,
    email: String,
    display_name: String,
    role: UserRole,
    csrf_token: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct BootstrapSummaryDto {
    balance_nano_usd: i64,
    today_spend_nano_usd: i64,
    today_requests: i64,
    active_keys_count: i64,
    healthy_channels_count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct BootstrapResponse {
    server_now_ms: i64,
    session: BootstrapSessionDto,
    summary: BootstrapSummaryDto,
    available_models: Vec<AvailableModelDto>,
}

async fn assemble_bootstrap_response(
    state: &AppState,
    session: BootstrapSessionDto,
    balance_nano_usd: i64,
) -> Result<BootstrapResponse, ApiError> {
    let server_now_ms = now_ms();
    let day_start_ms = utc_day_start_ms(server_now_ms);
    let user_id = session.user_id.clone();

    let (active_keys_count, healthy_channels_count, available_models, today_usage) = tokio::try_join!(
        keys::count_active_keys_for_user(&state.db.reader, &user_id, server_now_ms),
        channels::count_healthy_channels(&state.db.reader, server_now_ms),
        channels::list_enabled_models(&state.db.reader),
        observability::summarize_user_today_usage(&state.db.reader, &user_id, day_start_ms),
    )?;

    Ok(BootstrapResponse {
        server_now_ms,
        session,
        summary: BootstrapSummaryDto {
            balance_nano_usd,
            today_spend_nano_usd: today_usage.today_spend_nano_usd,
            today_requests: today_usage.today_requests,
            active_keys_count,
            healthy_channels_count,
        },
        available_models,
    })
}

async fn bootstrap_handler(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Response, ApiError> {
    let payload = assemble_bootstrap_response(
        &state,
        BootstrapSessionDto {
            user_id: user.user_id,
            email: user.email,
            display_name: user.display_name,
            role: user.role,
            csrf_token: user.csrf_token,
        },
        user.balance_nano_usd,
    )
    .await?;

    Ok(Json(payload).into_response())
}

async fn login_handler(
    State(state): State<AppState>,
    extensions: Extensions,
    method: Method,
    headers: HeaderMap,
    ApiJson(req): ApiJson<LoginRequest>,
) -> Result<Response, ApiError> {
    verify_csrf_headers(&method, &headers, None)?;

    let trimmed_email = req.email.trim();
    if trimmed_email.is_empty() || req.password.is_empty() {
        return Err(ApiError::invalid_credentials("invalid email or password"));
    }

    let normalized_email = trimmed_email.to_ascii_lowercase();
    let request_host = extract_single_header(&headers, header::HOST)?;
    let peer_ip = extract_client_ip_key(&extensions, &headers, &state.config.trusted_proxies);
    state.auth_limiter.consume_api(
        &format!("login:ip:{peer_ip}"),
        LOGIN_IP_RPM,
        "too many login attempts from this IP, please try again later",
    )?;
    state.auth_limiter.consume_api(
        &format!("login:acct:{normalized_email}"),
        LOGIN_ACCOUNT_RPM,
        "too many login attempts for this account, please try again later",
    )?;

    verify_turnstile_if_enabled(
        &state,
        req.turnstile_token.as_deref(),
        &peer_ip,
        request_host,
        TURNSTILE_ACTION_LOGIN,
    )
    .await?;

    let maybe_user = repo::find_user_by_email(&state.db.reader, &normalized_email).await?;

    let password_too_long = req.password.len() > MAX_PASSWORD_CHARS * 4
        || req.password.chars().count() > MAX_PASSWORD_CHARS;
    let password_probe = if password_too_long {
        "pilot-overlong-password-dummy-probe".to_string()
    } else {
        req.password
    };
    let stored_hash = if password_too_long {
        None
    } else {
        maybe_user.as_ref().map(|u| u.password_hash.clone())
    };
    // Hard Invariant #2: Argon2id verification MUST run outside SQLite transactions!
    let password_matches = tokio::task::spawn_blocking(move || {
        crypto::verify_password_or_dummy(&password_probe, stored_hash.as_deref())
    })
    .await
    .map_err(|_| ApiError::internal("password verification task failed"))?
    .map_err(|_| ApiError::internal("password verification failed"))?;

    if password_too_long || !password_matches {
        return Err(ApiError::invalid_credentials("invalid email or password"));
    }

    let Some(user) = maybe_user else {
        return Err(ApiError::invalid_credentials("invalid email or password"));
    };

    if user.status != UserStatus::Active {
        return Err(ApiError::forbidden("account has been disabled"));
    }

    let created = repo::create_session_for_user(&state.db, &user, now_ms()).await?;
    let cookie_header = build_session_cookie(&state.config, &created.raw_cookie_token)?;

    let payload = assemble_bootstrap_response(
        &state,
        BootstrapSessionDto {
            user_id: created.user_id,
            email: created.email,
            display_name: created.display_name,
            role: created.role,
            csrf_token: created.csrf_token,
        },
        created.balance_nano_usd,
    )
    .await?;

    let mut resp = Json(payload).into_response();
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().append(header::SET_COOKIE, cookie_header);
    Ok(resp)
}

async fn register_handler(
    State(state): State<AppState>,
    extensions: Extensions,
    method: Method,
    headers: HeaderMap,
    ApiJson(req): ApiJson<RegisterRequest>,
) -> Result<Response, ApiError> {
    verify_csrf_headers(&method, &headers, None)?;

    let reg_limit_msg = "too many registration attempts from this IP, please try again later";
    let peer_ip = extract_client_ip_key(&extensions, &headers, &state.config.trusted_proxies);
    let reg_key = format!("register:ip:{peer_ip}");
    state
        .auth_limiter
        .peek_api(&reg_key, REGISTER_IP_RPM, reg_limit_msg)?;

    let validated = (|| -> Result<(String, String, String), ApiError> {
        let email = normalize_and_validate_email(&req.email)?;
        let display = validate_display_name(&req.display_name)?;
        validate_password_length(&req.password)?;
        let invite = normalize_invite_code(&req.invite_code)?;
        Ok((email, display, invite))
    })();

    let (normalized_email, display_name, normalized_invite_code) = match validated {
        Ok(triple) => triple,
        Err(val_err) => {
            state
                .auth_limiter
                .consume_api(&reg_key, REGISTER_IP_RPM, reg_limit_msg)?;
            return Err(val_err);
        }
    };

    let request_host = extract_single_header(&headers, header::HOST)?;
    if let Err(captcha_err) = verify_turnstile_if_enabled(
        &state,
        req.turnstile_token.as_deref(),
        &peer_ip,
        request_host,
        TURNSTILE_ACTION_REGISTER,
    )
    .await
    {
        // Only consume rate-limit quota on client-side missing/invalid tokens;
        // do not penalize legitimate users with 429 during Cloudflare 503 outages.
        if captcha_err.status != StatusCode::SERVICE_UNAVAILABLE {
            state
                .auth_limiter
                .consume_api(&reg_key, REGISTER_IP_RPM, reg_limit_msg)?;
        }
        return Err(captcha_err);
    }

    // Fast read-only preflight rejects invalid/used/expired invite codes with ZERO Argon2id CPU cost
    let invite_valid =
        repo::preflight_invite_code_valid(&state.db.reader, &normalized_invite_code, now_ms())
            .await?;
    if !invite_valid {
        state
            .auth_limiter
            .consume_api(&reg_key, REGISTER_IP_RPM, reg_limit_msg)?;
        return Err(ApiError::code_invalid("invite code is invalid or expired"));
    }

    let password = req.password;
    // Hard Invariant #2: Argon2id hashing MUST run outside BEGIN IMMEDIATE SQLite transactions!
    let prehashed_password = tokio::task::spawn_blocking(move || crypto::hash_password(&password))
        .await
        .map_err(|_| ApiError::internal("password hashing task failed"))?
        .map_err(|_| ApiError::internal("password hashing failed"))?;

    let created = match repo::register_user_with_invite(
        &state.db,
        &normalized_email,
        &display_name,
        &prehashed_password,
        &normalized_invite_code,
        now_ms(),
    )
    .await
    {
        Ok(created) => {
            let _ = state
                .auth_limiter
                .consume_api(&reg_key, REGISTER_IP_RPM, reg_limit_msg);
            created
        }
        Err(err) => {
            if err.status == StatusCode::CONFLICT {
                state
                    .auth_limiter
                    .consume_api(&reg_key, REGISTER_IP_RPM, reg_limit_msg)?;
            }
            return Err(err);
        }
    };

    let cookie_header = build_session_cookie(&state.config, &created.raw_cookie_token)?;
    let payload = assemble_bootstrap_response(
        &state,
        BootstrapSessionDto {
            user_id: created.user_id,
            email: created.email,
            display_name: created.display_name,
            role: created.role,
            csrf_token: created.csrf_token,
        },
        created.balance_nano_usd,
    )
    .await?;

    let mut resp = Json(payload).into_response();
    *resp.status_mut() = StatusCode::CREATED;
    resp.headers_mut().append(header::SET_COOKIE, cookie_header);
    Ok(resp)
}

async fn logout_handler(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Response, ApiError> {
    repo::delete_session_by_id(&state.db, &user.session_id).await?;

    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::NO_CONTENT;
    if let Some(clear_cookie) = build_clear_session_cookie(&state.config) {
        resp.headers_mut().append(header::SET_COOKIE, clear_cookie);
    }
    Ok(resp)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangePasswordRequest {
    current_password: String,
    new_password: String,
}

impl std::fmt::Debug for ChangePasswordRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChangePasswordRequest")
            .field("current_password", &"[REDACTED]")
            .field("new_password", &"[REDACTED]")
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdminResetPasswordRequest {
    new_password: String,
}

impl std::fmt::Debug for AdminResetPasswordRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdminResetPasswordRequest")
            .field("new_password", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ServerAckResponse {
    server_now_ms: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RevokeInviteResponse {
    server_now_ms: i64,
    code: repo::InviteCodeDto,
}

async fn change_password_handler(
    State(state): State<AppState>,
    user: AuthUser,
    ApiJson(req): ApiJson<ChangePasswordRequest>,
) -> Result<Response, ApiError> {
    if req.current_password.is_empty() || req.current_password.chars().count() > MAX_PASSWORD_CHARS
    {
        return Err(ApiError::invalid_credentials("当前密码不正确"));
    }

    validate_new_password(&req.new_password, "newPassword")?;
    if req.new_password == req.current_password {
        return Err(ApiError::validation_failed("新密码不能与当前密码相同")
            .with_field("newPassword", "must differ from currentPassword"));
    }

    let Some(stored_hash) = repo::get_user_password_hash(&state.db.reader, &user.user_id).await?
    else {
        return Err(ApiError::session_expired("user account not found"));
    };

    let current_password = req.current_password;
    let new_password = req.new_password;

    // Hard Invariant #2: Argon2id verify + hash strictly outside SQLite transaction!
    let new_hash =
        tokio::task::spawn_blocking(move || -> Result<Option<String>, crypto::CryptoError> {
            if !crypto::verify_password(&current_password, &stored_hash)? {
                return Ok(None);
            }
            let hashed = crypto::hash_password(&new_password)?;
            Ok(Some(hashed))
        })
        .await
        .map_err(|_| ApiError::internal("password update task failed"))?
        .map_err(|_| ApiError::internal("password hashing failed"))?;

    let Some(new_hash) = new_hash else {
        return Err(ApiError::invalid_credentials("当前密码不正确"));
    };

    let server_now_ms = now_ms();
    repo::update_own_password_and_revoke_other_sessions(
        &state.db,
        &user.user_id,
        &user.session_id,
        &new_hash,
        server_now_ms,
    )
    .await?;

    Ok(Json(ServerAckResponse { server_now_ms }).into_response())
}

async fn admin_reset_user_password_handler(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Path(target_user_id): Path<String>,
    ApiJson(req): ApiJson<AdminResetPasswordRequest>,
) -> Result<Response, ApiError> {
    let target_id = target_user_id.trim().to_string();
    if target_id == admin.user_id {
        return Err(ApiError::validation_failed(
            "不能在此重置当前管理员自身密码，请使用左下角个人改密入口",
        ));
    }

    validate_new_password(&req.new_password, "newPassword")?;

    if !repo::user_exists(&state.db.reader, &target_id).await? {
        return Err(ApiError::not_found("user not found"));
    }

    let new_password = req.new_password;
    let new_hash = tokio::task::spawn_blocking(move || crypto::hash_password(&new_password))
        .await
        .map_err(|_| ApiError::internal("password hashing task failed"))?
        .map_err(|_| ApiError::internal("password hashing failed"))?;

    let server_now_ms = now_ms();
    repo::admin_reset_user_password(&state.db, &target_id, &new_hash, server_now_ms).await?;

    Ok(Json(ServerAckResponse { server_now_ms }).into_response())
}

async fn admin_revoke_invite_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(raw_code): Path<String>,
) -> Result<Response, ApiError> {
    let normalized = normalize_invite_code(&raw_code)
        .map_err(|_| ApiError::not_found("invite code not found"))?;
    let server_now_ms = now_ms();
    let code = repo::revoke_invite_code(&state.db, &normalized, server_now_ms).await?;
    Ok(Json(RevokeInviteResponse {
        server_now_ms,
        code,
    })
    .into_response())
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/bootstrap", get(bootstrap_handler))
        .route("/auth/login", post(login_handler))
        .route("/auth/register", post(register_handler))
        .route("/auth/logout", post(logout_handler))
        .route("/auth/password", post(change_password_handler))
        .route(
            "/admin/tenants/users/{id}/reset-password",
            post(admin_reset_user_password_handler),
        )
        .route(
            "/admin/codes/invites/{code}/revoke",
            post(admin_revoke_invite_handler),
        )
}
