use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};
use sqlx::{Sqlite, Transaction};

static MEMORY_DB_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug)]
pub struct DbPools {
    pub reader: SqlitePool,
    pub writer: SqlitePool,
}

impl DbPools {
    pub async fn connect(database_url: &str) -> Result<Self, sqlx::Error> {
        let effective_url = if database_url.trim() == "sqlite::memory:" {
            let seq = MEMORY_DB_SEQ.fetch_add(1, Ordering::Relaxed);
            format!("sqlite:file:pilot_mem_{seq}?mode=memory&cache=shared")
        } else {
            database_url.trim().to_string()
        };

        let base_opts = SqliteConnectOptions::from_str(&effective_url)?
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_millis(5000))
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .pragma("temp_store", "MEMORY")
            .pragma("wal_autocheckpoint", "1000");

        let writer_opts = base_opts.clone().create_if_missing(true);
        let writer = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .connect_with(writer_opts)
            .await?;

        // Force eager connection initialization so WAL files exist before reader pool opens.
        sqlx::query("SELECT 1").execute(&writer).await?;

        let reader_max = std::thread::available_parallelism()
            .map(|n| u32::try_from(n.get()).unwrap_or(8))
            .unwrap_or(4)
            .clamp(4, 32);

        let reader_opts = base_opts
            .create_if_missing(false)
            .pragma("query_only", "ON");
        let reader = SqlitePoolOptions::new()
            .max_connections(reader_max)
            .connect_with(reader_opts)
            .await?;

        Ok(Self { reader, writer })
    }

    pub async fn run_migrations(&self) -> Result<(), sqlx::migrate::MigrateError> {
        embedded_migrator().run(&self.writer).await
    }

    pub async fn begin_immediate(&self) -> Result<Transaction<'static, Sqlite>, sqlx::Error> {
        begin_immediate(&self.writer).await
    }

    pub async fn shutdown(&self) -> Result<(), sqlx::Error> {
        self.reader.close().await;
        if !self.writer.is_closed() {
            sqlx::query("PRAGMA optimize;")
                .execute(&self.writer)
                .await?;
            sqlx::query("PRAGMA wal_checkpoint(TRUNCATE);")
                .execute(&self.writer)
                .await?;
            self.writer.close().await;
        }
        Ok(())
    }
}

pub fn embedded_migrator() -> sqlx::migrate::Migrator {
    use std::borrow::Cow;

    use sqlx::SqlStr;
    use sqlx::migrate::{Migration, MigrationType, Migrator};

    Migrator {
        migrations: Cow::Owned(vec![
            Migration::new(
                1,
                Cow::Borrowed("init schema"),
                MigrationType::Simple,
                SqlStr::from_static(include_str!("../../migrations/0001_init_schema.sql")),
                false,
            ),
            Migration::new(
                2,
                Cow::Borrowed("slice8 cache pricing and channel caps"),
                MigrationType::Simple,
                SqlStr::from_static(include_str!(
                    "../../migrations/0002_slice8_cache_pricing_and_channel_caps.sql"
                )),
                false,
            ),
            Migration::new(
                3,
                Cow::Borrowed("v03 protocols and ops"),
                MigrationType::Simple,
                SqlStr::from_static(include_str!(
                    "../../migrations/0003_v03_protocols_and_ops.sql"
                )),
                false,
            ),
        ]),
        ..Migrator::DEFAULT
    }
}

pub async fn begin_immediate(
    writer: &SqlitePool,
) -> Result<Transaction<'static, Sqlite>, sqlx::Error> {
    writer.begin_with("BEGIN IMMEDIATE").await
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::collections::HashSet;

    use sqlx::Row;
    use tempfile::TempDir;

    use super::*;

    fn temp_db_url(dir: &TempDir) -> String {
        let db_path = dir.path().join("pilot_test.db");
        format!(
            "sqlite://{}?mode=rwc",
            db_path.to_string_lossy().replace('\\', "/")
        )
    }

    #[tokio::test]
    async fn connects_with_six_pragmas_and_runs_all_ten_table_migrations() {
        let dir = TempDir::new().unwrap();
        let pools = DbPools::connect(&temp_db_url(&dir)).await.unwrap();
        pools.run_migrations().await.unwrap();

        assert_eq!(pools.writer.options().get_max_connections(), 1);
        assert!(pools.reader.options().get_max_connections() >= 4);

        let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode;")
            .fetch_one(&pools.writer)
            .await
            .unwrap();
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");

        let fk_writer: i64 = sqlx::query_scalar("PRAGMA foreign_keys;")
            .fetch_one(&pools.writer)
            .await
            .unwrap();
        assert_eq!(fk_writer, 1);

        let synchronous: i64 = sqlx::query_scalar("PRAGMA synchronous;")
            .fetch_one(&pools.writer)
            .await
            .unwrap();
        assert_eq!(synchronous, 1); // 1 = NORMAL

        let temp_store: i64 = sqlx::query_scalar("PRAGMA temp_store;")
            .fetch_one(&pools.writer)
            .await
            .unwrap();
        assert_eq!(temp_store, 2); // 2 = MEMORY

        let autocheckpoint: i64 = sqlx::query_scalar("PRAGMA wal_autocheckpoint;")
            .fetch_one(&pools.writer)
            .await
            .unwrap();
        assert_eq!(autocheckpoint, 1000);

        let busy_timeout: i64 = sqlx::query_scalar("PRAGMA busy_timeout;")
            .fetch_one(&pools.writer)
            .await
            .unwrap();
        assert_eq!(busy_timeout, 5000);

        let reader_query_only: i64 = sqlx::query_scalar("PRAGMA query_only;")
            .fetch_one(&pools.reader)
            .await
            .unwrap();
        assert_eq!(reader_query_only, 1);

        let rows = sqlx::query(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name != '_sqlx_migrations'",
        )
        .fetch_all(&pools.reader)
        .await
        .unwrap();
        let tables: HashSet<String> = rows.into_iter().map(|r| r.get("name")).collect();
        let expected: HashSet<String> = [
            "users",
            "sessions",
            "invite_codes",
            "redemption_codes",
            "wallet_ledger",
            "virtual_keys",
            "channels",
            "channel_keys",
            "model_pricings",
            "usage_logs",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(tables, expected);

        // Verify privacy invariant: usage_logs must have zero prompt/completion text columns
        let cols = sqlx::query("PRAGMA table_info(usage_logs);")
            .fetch_all(&pools.reader)
            .await
            .unwrap();
        let col_names: Vec<String> = cols.into_iter().map(|r| r.get("name")).collect();
        for col in &col_names {
            assert!(
                col == "prompt_tokens"
                    || col == "completion_tokens"
                    || (!col.contains("prompt")
                        && !col.contains("completion")
                        && !col.contains("message")),
                "unexpected privacy-sensitive column in usage_logs: {col}"
            );
        }

        pools.shutdown().await.unwrap();
        assert!(pools.reader.is_closed());
        assert!(pools.writer.is_closed());
    }

    #[tokio::test]
    async fn enforces_foreign_keys_and_rejects_writes_on_reader_pool() {
        let dir = TempDir::new().unwrap();
        let pools = DbPools::connect(&temp_db_url(&dir)).await.unwrap();
        pools.run_migrations().await.unwrap();

        // Reader pool MUST reject write operations
        let reader_write_err = sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, role, status, balance_nano_usd, created_at_ms, updated_at_ms)
             VALUES ('u_ro', 'ro@example.com', 'RO', 'hash', 'user', 'active', 0, 1, 1)",
        )
        .execute(&pools.reader)
        .await
        .unwrap_err();
        assert!(
            reader_write_err
                .to_string()
                .to_ascii_lowercase()
                .contains("readonly")
                || reader_write_err
                    .to_string()
                    .to_ascii_lowercase()
                    .contains("read-only"),
            "unexpected reader write error: {reader_write_err}"
        );

        // Foreign key violation on writer pool MUST fail
        let fk_err = sqlx::query(
            "INSERT INTO sessions (id, user_id, csrf_token, expires_at_ms, created_at_ms)
             VALUES ('sess_orphan', 'nonexistent_user', 'csrf', 999999, 1)",
        )
        .execute(&pools.writer)
        .await
        .unwrap_err();
        assert!(
            fk_err
                .to_string()
                .to_ascii_lowercase()
                .contains("foreign key"),
            "expected foreign key constraint failure, got: {fk_err}"
        );

        // Writer begin_immediate inserts admin user and session atomically, visible to reader
        let mut tx = pools.begin_immediate().await.unwrap();
        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, role, status, balance_nano_usd, created_at_ms, updated_at_ms)
             VALUES ('u_admin', 'admin@example.com', 'Admin', 'hash', 'admin', 'active', 0, 100, 100)",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO sessions (id, user_id, csrf_token, expires_at_ms, created_at_ms)
             VALUES ('sess_1', 'u_admin', 'csrf_tok', 200000, 100)",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let sess_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE user_id = 'u_admin'")
                .fetch_one(&pools.reader)
                .await
                .unwrap();
        assert_eq!(sess_count, 1);

        // ON DELETE CASCADE must delete session when user is deleted
        sqlx::query("DELETE FROM users WHERE id = 'u_admin'")
            .execute(&pools.writer)
            .await
            .unwrap();
        let sess_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions")
            .fetch_one(&pools.reader)
            .await
            .unwrap();
        assert_eq!(sess_after, 0);

        pools.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn shared_memory_url_shares_schema_between_writer_and_reader() {
        let pools = DbPools::connect("sqlite::memory:").await.unwrap();
        pools.run_migrations().await.unwrap();
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'")
                .fetch_one(&pools.reader)
                .await
                .unwrap();
        assert!(count >= 10);
        pools.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn embedded_migrator_matches_directory_source_checksums_and_descriptions() {
        let dir_migrator = sqlx::migrate::Migrator::new(std::path::Path::new("./migrations"))
            .await
            .unwrap();
        let embedded = embedded_migrator();
        assert_eq!(embedded.migrations.len(), dir_migrator.migrations.len());
        for (emb, disk) in embedded
            .migrations
            .iter()
            .zip(dir_migrator.migrations.iter())
        {
            assert_eq!(emb.version, disk.version);
            assert_eq!(emb.description, disk.description);
            assert_eq!(emb.migration_type, disk.migration_type);
            assert_eq!(emb.no_tx, disk.no_tx);
            assert_eq!(emb.checksum, disk.checksum);
        }
    }
}
