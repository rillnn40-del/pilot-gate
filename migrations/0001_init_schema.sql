-- Pilot Gate Initial SQLite Schema (0001_init_schema.sql)
-- Monetary amounts: i64 nano-USD ($1.00 = 1_000_000_000)
-- Timestamps: i64 UTC milliseconds (*_ms)
-- Privacy invariant: usage_logs stores strictly metadata; NO prompt or completion text columns.

CREATE TABLE users (
    id TEXT PRIMARY KEY,
    email TEXT NOT NULL UNIQUE COLLATE NOCASE,
    display_name TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('admin', 'user')),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'disabled')),
    balance_nano_usd INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    csrf_token TEXT NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX idx_sessions_user_id ON sessions (user_id);
CREATE INDEX idx_sessions_expires_at_ms ON sessions (expires_at_ms);

CREATE TABLE invite_codes (
    code TEXT PRIMARY KEY,
    note TEXT NOT NULL DEFAULT '',
    created_by TEXT NOT NULL REFERENCES users(id),
    used_by TEXT REFERENCES users(id),
    used_at_ms INTEGER,
    expires_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE redemption_codes (
    code TEXT PRIMARY KEY,
    amount_nano_usd INTEGER NOT NULL CHECK (amount_nano_usd > 0),
    batch_tag TEXT NOT NULL DEFAULT '',
    created_by TEXT NOT NULL REFERENCES users(id),
    redeemed_by TEXT REFERENCES users(id),
    redeemed_at_ms INTEGER,
    expires_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE wallet_ledger (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('redeem', 'admin_adjust', 'usage_charge')),
    delta_nano_usd INTEGER NOT NULL,
    balance_after_nano_usd INTEGER NOT NULL,
    ref_id TEXT,
    note TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX idx_wallet_ledger_user_created
    ON wallet_ledger (user_id, created_at_ms DESC, id DESC);

CREATE TABLE virtual_keys (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    key_hash TEXT NOT NULL UNIQUE,
    key_mask TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    rpm_limit INTEGER NOT NULL DEFAULT 60 CHECK (rpm_limit BETWEEN 1 AND 10000),
    quota_limit_nano_usd INTEGER CHECK (quota_limit_nano_usd IS NULL OR quota_limit_nano_usd >= 0),
    quota_used_nano_usd INTEGER NOT NULL DEFAULT 0 CHECK (quota_used_nano_usd >= 0),
    allowed_models_json TEXT NOT NULL DEFAULT '[]',
    expires_at_ms INTEGER,
    version INTEGER NOT NULL DEFAULT 1,
    last_used_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX idx_virtual_keys_user_created
    ON virtual_keys (user_id, created_at_ms DESC);

CREATE TABLE channels (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    base_url TEXT NOT NULL,
    priority INTEGER NOT NULL DEFAULT 1,
    weight INTEGER NOT NULL DEFAULT 100 CHECK (weight BETWEEN 1 AND 1000),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    model_map_json TEXT NOT NULL DEFAULT '{}',
    timeout_ms INTEGER NOT NULL DEFAULT 30000 CHECK (timeout_ms BETWEEN 1000 AND 300000),
    version INTEGER NOT NULL DEFAULT 1,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE channel_keys (
    id TEXT PRIMARY KEY,
    channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    label TEXT NOT NULL DEFAULT '',
    key_ciphertext BLOB NOT NULL,
    key_mask TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    cooldown_until_ms INTEGER,
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    last_used_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX idx_channel_keys_channel_id ON channel_keys (channel_id);

CREATE TABLE model_pricings (
    model_id TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    input_nano_per_1m INTEGER NOT NULL CHECK (input_nano_per_1m >= 0),
    output_nano_per_1m INTEGER NOT NULL CHECK (output_nano_per_1m >= 0),
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE usage_logs (
    id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    virtual_key_id TEXT REFERENCES virtual_keys(id) ON DELETE SET NULL,
    virtual_key_mask TEXT NOT NULL,
    channel_id TEXT,
    channel_name TEXT,
    model TEXT NOT NULL,
    is_stream INTEGER NOT NULL DEFAULT 0 CHECK (is_stream IN (0, 1)),
    status_code INTEGER NOT NULL,
    error_code TEXT,
    prompt_tokens INTEGER NOT NULL DEFAULT 0,
    completion_tokens INTEGER NOT NULL DEFAULT 0,
    is_estimated_usage INTEGER NOT NULL DEFAULT 0 CHECK (is_estimated_usage IN (0, 1)),
    cost_nano_usd INTEGER NOT NULL DEFAULT 0,
    ttft_ms INTEGER,
    duration_ms INTEGER NOT NULL,
    failover_attempts INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX idx_usage_logs_user_created
    ON usage_logs (user_id, created_at_ms DESC, id DESC);

CREATE INDEX idx_usage_logs_created
    ON usage_logs (created_at_ms DESC, id DESC);
