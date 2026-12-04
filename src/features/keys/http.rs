use axum::body::Body;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch};
use axum::{Json, Router};
use serde::{Deserialize, Deserializer, Serialize};
use tower_http::request_id::RequestId;

use super::domain::{
    validate_and_dedup_allowed_models, validate_expires_at_ms, validate_key_name,
    validate_quota_limit_nano_usd, validate_rpm_limit,
};
use super::repo::{self, CreateVirtualKeySpec, UpdateVirtualKeySpec, VirtualKeyDto};
use crate::app::AppState;
use crate::features::auth::AuthUser;
use crate::shared::error::{ApiError, ApiJson, now_ms};

fn deserialize_patch_nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

fn attach_req_id(mut err: ApiError, req_id: Option<Extension<RequestId>>) -> ApiError {
    if let Some(Extension(rid)) = req_id
        && let Ok(id_str) = rid.header_value().to_str()
    {
        err = err.with_request_id(id_str);
    }
    err
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ListKeysResponse {
    server_now_ms: i64,
    keys: Vec<VirtualKeyDto>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateKeyRequest {
    name: String,
    rpm_limit: i64,
    #[serde(default)]
    quota_limit_nano_usd: Option<i64>,
    #[serde(default)]
    allowed_models: Vec<String>,
    #[serde(default)]
    expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateKeyResponse {
    server_now_ms: i64,
    key: VirtualKeyDto,
    plaintext_key: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateKeyRequest {
    expected_version: i64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    rpm_limit: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_patch_nullable")]
    quota_limit_nano_usd: Option<Option<i64>>,
    #[serde(default)]
    allowed_models: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_patch_nullable")]
    expires_at_ms: Option<Option<i64>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateKeyResponse {
    server_now_ms: i64,
    key: VirtualKeyDto,
}

async fn list_keys_handler(
    State(state): State<AppState>,
    req_id: Option<Extension<RequestId>>,
    user: AuthUser,
) -> Result<Response, ApiError> {
    let keys = repo::list_keys_for_user(&state.db.reader, &user.user_id)
        .await
        .map_err(|err| attach_req_id(err, req_id))?;

    Ok(Json(ListKeysResponse {
        server_now_ms: now_ms(),
        keys,
    })
    .into_response())
}

async fn create_key_handler(
    State(state): State<AppState>,
    req_id: Option<Extension<RequestId>>,
    user: AuthUser,
    ApiJson(req): ApiJson<CreateKeyRequest>,
) -> Result<Response, ApiError> {
    let now = now_ms();
    let result = async {
        let name = validate_key_name(&req.name)?;
        let rpm_limit = validate_rpm_limit(req.rpm_limit)?;
        let quota_limit_nano_usd = validate_quota_limit_nano_usd(req.quota_limit_nano_usd)?;
        let allowed_models = validate_and_dedup_allowed_models(&req.allowed_models)?;
        let expires_at_ms = validate_expires_at_ms(req.expires_at_ms, now)?;

        repo::create_virtual_key(
            &state.db,
            CreateVirtualKeySpec {
                user_id: user.user_id,
                name,
                rpm_limit,
                quota_limit_nano_usd,
                allowed_models,
                expires_at_ms,
            },
            now,
        )
        .await
    }
    .await
    .map_err(|err| attach_req_id(err, req_id))?;

    let mut resp = Json(CreateKeyResponse {
        server_now_ms: now,
        key: result.key,
        plaintext_key: result.plaintext_key,
    })
    .into_response();
    *resp.status_mut() = StatusCode::CREATED;
    Ok(resp)
}

async fn update_key_handler(
    State(state): State<AppState>,
    req_id: Option<Extension<RequestId>>,
    user: AuthUser,
    Path(id): Path<String>,
    ApiJson(req): ApiJson<UpdateKeyRequest>,
) -> Result<Response, ApiError> {
    let now = now_ms();
    let updated = async {
        let name = match req.name {
            Some(ref raw_name) => Some(validate_key_name(raw_name)?),
            None => None,
        };
        let rpm_limit = match req.rpm_limit {
            Some(raw_rpm) => Some(validate_rpm_limit(raw_rpm)?),
            None => None,
        };
        let quota_limit_nano_usd = match req.quota_limit_nano_usd {
            Some(raw_quota) => Some(validate_quota_limit_nano_usd(raw_quota)?),
            None => None,
        };
        let allowed_models = match req.allowed_models {
            Some(ref raw_models) => Some(validate_and_dedup_allowed_models(raw_models)?),
            None => None,
        };

        repo::update_virtual_key(
            &state.db,
            &user.user_id,
            &id,
            UpdateVirtualKeySpec {
                expected_version: req.expected_version,
                name,
                enabled: req.enabled,
                rpm_limit,
                quota_limit_nano_usd,
                allowed_models,
                expires_at_ms: req.expires_at_ms,
            },
            now,
        )
        .await
    }
    .await
    .map_err(|err| attach_req_id(err, req_id))?;

    if updated.invalidate_limiter {
        state.rate_limiter.invalidate(&id);
    }

    Ok(Json(UpdateKeyResponse {
        server_now_ms: now,
        key: updated.key,
    })
    .into_response())
}

async fn delete_key_handler(
    State(state): State<AppState>,
    req_id: Option<Extension<RequestId>>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    repo::delete_virtual_key(&state.db, &user.user_id, &id)
        .await
        .map_err(|err| attach_req_id(err, req_id))?;

    state.rate_limiter.invalidate(&id);

    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::NO_CONTENT;
    Ok(resp)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/keys", get(list_keys_handler).post(create_key_handler))
        .route(
            "/keys/{id}",
            patch(update_key_handler).delete(delete_key_handler),
        )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn update_key_request_distinguishes_omitted_from_explicit_null_for_nullable_fields() {
        let omitted: UpdateKeyRequest =
            serde_json::from_str(r#"{"expectedVersion": 2, "enabled": false}"#).unwrap();
        assert_eq!(omitted.expected_version, 2);
        assert_eq!(omitted.enabled, Some(false));
        assert_eq!(omitted.quota_limit_nano_usd, None);
        assert_eq!(omitted.expires_at_ms, None);

        let explicit_null: UpdateKeyRequest = serde_json::from_str(
            r#"{"expectedVersion": 3, "quotaLimitNanoUsd": null, "expiresAtMs": null}"#,
        )
        .unwrap();
        assert_eq!(explicit_null.expected_version, 3);
        assert_eq!(explicit_null.quota_limit_nano_usd, Some(None));
        assert_eq!(explicit_null.expires_at_ms, Some(None));

        let explicit_value: UpdateKeyRequest = serde_json::from_str(
            r#"{"expectedVersion": 4, "quotaLimitNanoUsd": 1500, "expiresAtMs": 1900000000000}"#,
        )
        .unwrap();
        assert_eq!(explicit_value.quota_limit_nano_usd, Some(Some(1500)));
        assert_eq!(explicit_value.expires_at_ms, Some(Some(1_900_000_000_000)));
    }
}
