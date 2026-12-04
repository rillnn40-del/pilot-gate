-- Pilot Gate v0.3 Incremental Migration (0003_v03_protocols_and_ops.sql)
ALTER TABLE channels
    ADD COLUMN upstream_protocol TEXT NOT NULL DEFAULT 'openai'
    CHECK (upstream_protocol IN ('openai', 'anthropic'));

ALTER TABLE channels
    ADD COLUMN use_outbound_proxy INTEGER NOT NULL DEFAULT 1
    CHECK (use_outbound_proxy IN (0, 1));

ALTER TABLE invite_codes
    ADD COLUMN revoked_at_ms INTEGER;

ALTER TABLE redemption_codes
    ADD COLUMN revoked_at_ms INTEGER;
