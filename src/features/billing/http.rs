use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tower_http::request_id::RequestId;

use super::domain::{
    normalize_redemption_code, validate_balance_adjustment, validate_create_invites,
    validate_create_redemptions,
};
use super::repo::{self, LedgerEntryDto, RedemptionCodeDto};
use crate::app::AppState;
use crate::features::auth::{
    self, AdminUser, AdminUserDto, AuthUser, InviteCodeDto, REDEEM_USER_RPM, UserRole, UserStatus,
};
use crate::features::keys;
use crate::features::observability::{self, WalletBucketDto};
use crate::shared::error::{ApiError, ApiJson, now_ms};

const DEFAULT_RECENT_LEDGER_LIMIT: i64 = 100;
const DEFAULT_TENANTS_LIST_LIMIT: i64 = 200;
const MAX_TENANTS_LIST_LIMIT: i64 = 500;

type MaybeReqId = Option<Extension<RequestId>>;

fn attach_req_id(mut err: ApiError, maybe_req_id: &MaybeReqId) -> ApiError {
    if let Some(Extension(rid)) = maybe_req_id
        && let Ok(id_str) = rid.header_value().to_str()
    {
        err = err.with_request_id(id_str);
    }
    err
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WalletOverviewResponse {
    server_now_ms: i64,
    balance_nano_usd: i64,
    total_redeemed_nano_usd: i64,
    #[serde(rename = "spend24hNanoUsd")]
    spend_24h_nano_usd: i64,
    buckets: Vec<WalletBucketDto>,
    ledger: Vec<LedgerEntryDto>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RedeemRequest {
    code: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RedeemResponse {
    server_now_ms: i64,
    redeemed_nano_usd: i64,
    balance_nano_usd: i64,
    ledger_item: LedgerEntryDto,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AdminUserResponseDto {
    id: String,
    email: String,
    display_name: String,
    role: UserRole,
    status: UserStatus,
    balance_nano_usd: i64,
    active_keys_count: i64,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl AdminUserResponseDto {
    fn from_user_and_active_keys(user: AdminUserDto, active_keys_count: i64) -> Self {
        Self {
            id: user.id,
            email: user.email,
            display_name: user.display_name,
            role: user.role,
            status: user.status,
            balance_nano_usd: user.balance_nano_usd,
            active_keys_count,
            created_at_ms: user.created_at_ms,
            updated_at_ms: user.updated_at_ms,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdminTenantsQuery {
    limit: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AdminTenantsSummaryDto {
    total_users: i64,
    active_users: i64,
    total_invites: i64,
    unused_invites: i64,
    total_redemptions: i64,
    unredeemed_total_nano_usd: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AdminTenantsResponse {
    server_now_ms: i64,
    summary: AdminTenantsSummaryDto,
    users: Vec<AdminUserResponseDto>,
    invite_codes: Vec<InviteCodeDto>,
    redemption_codes: Vec<RedemptionCodeDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RevokeRedemptionResponse {
    server_now_ms: i64,
    code: RedemptionCodeDto,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdjustBalanceRequest {
    delta_nano_usd: i64,
    note: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateUserStatusRequest {
    status: UserStatus,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AdminSingleUserResponse {
    server_now_ms: i64,
    user: AdminUserResponseDto,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateInvitesRequest {
    count: i64,
    note: Option<String>,
    expires_in_days: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateInvitesResponse {
    server_now_ms: i64,
    codes: Vec<InviteCodeDto>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateRedemptionsRequest {
    count: i64,
    amount_nano_usd: i64,
    batch_tag: Option<String>,
    expires_in_days: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateRedemptionsResponse {
    server_now_ms: i64,
    codes: Vec<RedemptionCodeDto>,
}

async fn wallet_overview_handler(
    State(state): State<AppState>,
    maybe_req_id: MaybeReqId,
    user: AuthUser,
) -> Result<Response, ApiError> {
    let server_now_ms = now_ms();

    let (maybe_status_balance, usage_buckets, total_redeemed_nano_usd) = tokio::try_join!(
        auth::get_user_balance_and_status(&state.db.reader, &user.user_id),
        observability::summarize_user_24h_and_14d_buckets(
            &state.db.reader,
            &user.user_id,
            server_now_ms,
        ),
        repo::sum_user_redeemed_nano_usd(&state.db.reader, &user.user_id),
    )
    .map_err(|err| attach_req_id(ApiError::from(err), &maybe_req_id))?;

    let Some((status, balance_nano_usd)) = maybe_status_balance else {
        return Err(attach_req_id(
            ApiError::session_expired("session user not found"),
            &maybe_req_id,
        ));
    };
    if status != UserStatus::Active {
        return Err(attach_req_id(
            ApiError::session_expired("account has been disabled"),
            &maybe_req_id,
        ));
    }

    let ledger =
        repo::list_user_recent_ledger(&state.db.reader, &user.user_id, DEFAULT_RECENT_LEDGER_LIMIT)
            .await
            .map_err(|err| attach_req_id(err, &maybe_req_id))?;

    Ok(Json(WalletOverviewResponse {
        server_now_ms,
        balance_nano_usd,
        total_redeemed_nano_usd,
        spend_24h_nano_usd: usage_buckets.spend_24h_nano_usd,
        buckets: usage_buckets.buckets,
        ledger,
    })
    .into_response())
}

async fn wallet_redeem_handler(
    State(state): State<AppState>,
    maybe_req_id: MaybeReqId,
    user: AuthUser,
    ApiJson(req): ApiJson<RedeemRequest>,
) -> Result<Response, ApiError> {
    let redeem_limit_msg = "too many voucher redemption attempts, please try again later";
    let redeem_key = format!("redeem:user:{}", user.user_id);
    state
        .auth_limiter
        .peek_api(&redeem_key, REDEEM_USER_RPM, redeem_limit_msg)
        .map_err(|err| attach_req_id(err, &maybe_req_id))?;

    let normalized_code = match normalize_redemption_code(&req.code) {
        Ok(c) => c,
        Err(val_err) => {
            state
                .auth_limiter
                .consume_api(&redeem_key, REDEEM_USER_RPM, redeem_limit_msg)
                .map_err(|rl_err| attach_req_id(rl_err, &maybe_req_id))?;
            return Err(attach_req_id(val_err, &maybe_req_id));
        }
    };

    let server_now_ms = now_ms();
    let outcome =
        match repo::redeem_code(&state.db, &user.user_id, &normalized_code, server_now_ms).await {
            Ok(ok) => ok,
            Err(err) => {
                if err.code == "CODE_INVALID" {
                    state
                        .auth_limiter
                        .consume_api(&redeem_key, REDEEM_USER_RPM, redeem_limit_msg)
                        .map_err(|rl_err| attach_req_id(rl_err, &maybe_req_id))?;
                }
                return Err(attach_req_id(err, &maybe_req_id));
            }
        };

    Ok(Json(RedeemResponse {
        server_now_ms,
        redeemed_nano_usd: outcome.redeemed_nano_usd,
        balance_nano_usd: outcome.balance_nano_usd,
        ledger_item: outcome.ledger_item,
    })
    .into_response())
}

async fn admin_list_tenants_handler(
    State(state): State<AppState>,
    maybe_req_id: MaybeReqId,
    AdminUser(_admin): AdminUser,
    Query(query): Query<AdminTenantsQuery>,
) -> Result<Response, ApiError> {
    let raw_limit = query.limit.unwrap_or(DEFAULT_TENANTS_LIST_LIMIT);
    if raw_limit <= 0 {
        return Err(attach_req_id(
            ApiError::validation_failed("limit must be at least 1")
                .with_field("limit", "must be at least 1"),
            &maybe_req_id,
        ));
    }
    let effective_limit = raw_limit.min(MAX_TENANTS_LIST_LIMIT);
    let server_now_ms = now_ms();

    let (raw_users, invite_codes, redemption_codes, active_keys_map, auth_summary, rdm_summary) =
        tokio::try_join!(
            auth::list_users_bounded(&state.db.reader, effective_limit),
            auth::list_invite_codes_bounded(&state.db.reader, effective_limit),
            repo::list_redemption_codes_bounded(&state.db.reader, effective_limit),
            async {
                keys::count_active_keys_by_users(&state.db.reader, server_now_ms)
                    .await
                    .map_err(ApiError::from)
            },
            auth::summarize_users_and_invites(&state.db.reader, server_now_ms),
            repo::summarize_redemption_codes(&state.db.reader, server_now_ms),
        )
        .map_err(|err| attach_req_id(err, &maybe_req_id))?;

    let users = raw_users
        .into_iter()
        .map(|u| {
            let active_keys_count = active_keys_map.get(&u.id).copied().unwrap_or(0);
            AdminUserResponseDto::from_user_and_active_keys(u, active_keys_count)
        })
        .collect();

    Ok(Json(AdminTenantsResponse {
        server_now_ms,
        summary: AdminTenantsSummaryDto {
            total_users: auth_summary.total_users,
            active_users: auth_summary.active_users,
            total_invites: auth_summary.total_invites,
            unused_invites: auth_summary.unused_invites,
            total_redemptions: rdm_summary.total_redemptions,
            unredeemed_total_nano_usd: rdm_summary.unredeemed_total_nano_usd,
        },
        users,
        invite_codes,
        redemption_codes,
    })
    .into_response())
}

async fn admin_adjust_balance_handler(
    State(state): State<AppState>,
    maybe_req_id: MaybeReqId,
    AdminUser(admin): AdminUser,
    Path(target_user_id): Path<String>,
    ApiJson(req): ApiJson<AdjustBalanceRequest>,
) -> Result<Response, ApiError> {
    let validated = validate_balance_adjustment(req.delta_nano_usd, &req.note)
        .map_err(|err| attach_req_id(err, &maybe_req_id))?;

    let server_now_ms = now_ms();
    let updated_user = repo::admin_adjust_user_balance(
        &state.db,
        &admin.user_id,
        &target_user_id,
        validated.delta_nano_usd,
        &validated.note,
        server_now_ms,
    )
    .await
    .map_err(|err| attach_req_id(err, &maybe_req_id))?;

    let active_keys_count =
        keys::count_active_keys_for_user(&state.db.reader, &updated_user.id, server_now_ms)
            .await
            .map_err(|err| attach_req_id(ApiError::from(err), &maybe_req_id))?;

    Ok(Json(AdminSingleUserResponse {
        server_now_ms,
        user: AdminUserResponseDto::from_user_and_active_keys(updated_user, active_keys_count),
    })
    .into_response())
}

async fn admin_update_user_status_handler(
    State(state): State<AppState>,
    maybe_req_id: MaybeReqId,
    AdminUser(admin): AdminUser,
    Path(target_user_id): Path<String>,
    ApiJson(req): ApiJson<UpdateUserStatusRequest>,
) -> Result<Response, ApiError> {
    let server_now_ms = now_ms();
    let updated_user = auth::set_user_status(
        &state.db,
        &admin.user_id,
        &target_user_id,
        req.status,
        server_now_ms,
    )
    .await
    .map_err(|err| attach_req_id(err, &maybe_req_id))?;

    let active_keys_count =
        keys::count_active_keys_for_user(&state.db.reader, &updated_user.id, server_now_ms)
            .await
            .map_err(|err| attach_req_id(ApiError::from(err), &maybe_req_id))?;

    Ok(Json(AdminSingleUserResponse {
        server_now_ms,
        user: AdminUserResponseDto::from_user_and_active_keys(updated_user, active_keys_count),
    })
    .into_response())
}

async fn admin_create_invites_handler(
    State(state): State<AppState>,
    maybe_req_id: MaybeReqId,
    AdminUser(admin): AdminUser,
    ApiJson(req): ApiJson<CreateInvitesRequest>,
) -> Result<Response, ApiError> {
    let server_now_ms = now_ms();
    let validated = validate_create_invites(
        req.count,
        req.note.as_deref(),
        req.expires_in_days,
        server_now_ms,
    )
    .map_err(|err| attach_req_id(err, &maybe_req_id))?;

    let codes = auth::issue_invite_codes(
        &state.db,
        &admin.user_id,
        validated.count,
        &validated.note,
        validated.expires_at_ms,
        server_now_ms,
    )
    .await
    .map_err(|err| attach_req_id(err, &maybe_req_id))?;

    let mut resp = Json(CreateInvitesResponse {
        server_now_ms,
        codes,
    })
    .into_response();
    *resp.status_mut() = StatusCode::CREATED;
    Ok(resp)
}

async fn admin_create_redemptions_handler(
    State(state): State<AppState>,
    maybe_req_id: MaybeReqId,
    AdminUser(admin): AdminUser,
    ApiJson(req): ApiJson<CreateRedemptionsRequest>,
) -> Result<Response, ApiError> {
    let server_now_ms = now_ms();
    let validated = validate_create_redemptions(
        req.count,
        req.amount_nano_usd,
        req.batch_tag.as_deref(),
        req.expires_in_days,
        server_now_ms,
    )
    .map_err(|err| attach_req_id(err, &maybe_req_id))?;

    let codes = repo::issue_redemption_codes(&state.db, &admin.user_id, &validated, server_now_ms)
        .await
        .map_err(|err| attach_req_id(err, &maybe_req_id))?;

    let mut resp = Json(CreateRedemptionsResponse {
        server_now_ms,
        codes,
    })
    .into_response();
    *resp.status_mut() = StatusCode::CREATED;
    Ok(resp)
}

async fn admin_revoke_redemption_handler(
    State(state): State<AppState>,
    maybe_req_id: MaybeReqId,
    _admin: AdminUser,
    Path(raw_code): Path<String>,
) -> Result<Response, ApiError> {
    let normalized = normalize_redemption_code(&raw_code).map_err(|_| {
        attach_req_id(
            ApiError::not_found("redemption code not found"),
            &maybe_req_id,
        )
    })?;
    let server_now_ms = now_ms();
    let code = repo::revoke_redemption_code(&state.db, &normalized, server_now_ms)
        .await
        .map_err(|err| attach_req_id(err, &maybe_req_id))?;
    Ok(Json(RevokeRedemptionResponse {
        server_now_ms,
        code,
    })
    .into_response())
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/wallet/overview", get(wallet_overview_handler))
        .route("/wallet/redeem", post(wallet_redeem_handler))
        .route("/admin/tenants", get(admin_list_tenants_handler))
        .route(
            "/admin/tenants/users/{id}/adjust-balance",
            post(admin_adjust_balance_handler),
        )
        .route(
            "/admin/tenants/users/{id}/status",
            patch(admin_update_user_status_handler),
        )
        .route("/admin/codes/invites", post(admin_create_invites_handler))
        .route(
            "/admin/codes/redemptions",
            post(admin_create_redemptions_handler),
        )
        .route(
            "/admin/codes/redemptions/{code}/revoke",
            post(admin_revoke_redemption_handler),
        )
}
