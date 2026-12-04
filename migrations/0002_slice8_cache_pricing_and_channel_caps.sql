-- Pilot Gate Slice 8 Incremental Migration (0002_slice8_cache_pricing_and_channel_caps.sql)
-- Strictly additive `ALTER TABLE ... ADD COLUMN` statements for zero-downtime upgrade of existing v0.1 SQLite DBs.

-- 1. Channel-level toggle for injecting `stream_options: {"include_usage": true}` on streaming requests
ALTER TABLE channels
    ADD COLUMN inject_include_usage INTEGER NOT NULL DEFAULT 1
    CHECK (inject_include_usage IN (0, 1));

-- 2. Optional discounted price per 1M cached prompt tokens (NULL = fallback to input_nano_per_1m)
ALTER TABLE model_pricings
    ADD COLUMN cached_input_nano_per_1m INTEGER
    CHECK (cached_input_nano_per_1m IS NULL OR cached_input_nano_per_1m >= 0);

-- 3. Recorded prompt cache hit tokens on usage_logs (metadata only)
ALTER TABLE usage_logs
    ADD COLUMN cached_tokens INTEGER NOT NULL DEFAULT 0
    CHECK (cached_tokens >= 0);
