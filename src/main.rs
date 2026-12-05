use std::process::ExitCode;
use std::time::Duration;

use pilot_gate::app::{
    AppState, build_app_with_spa, serve_with_bounded_shutdown, spawn_maintenance_worker,
};
use pilot_gate::features::auth::ensure_bootstrap_accounts;
use pilot_gate::features::channels::ensure_dev_channels_and_pricings;
use pilot_gate::shared::config::AppConfig;
use pilot_gate::shared::db::DbPools;
use pilot_gate::shared::embedded_spa::{EmbeddedSpa, SpaRuntimeOptions};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    init_tracing();

    if let Err(err) = run().await {
        tracing::error!(error = %err, "pilot-gate terminated with startup or runtime error");
        eprintln!("pilot-gate error: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let use_json = std::env::var("PILOT_LOG_FORMAT")
        .map(|v| v.eq_ignore_ascii_case("json"))
        .unwrap_or(false);

    if use_json {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .json()
            .try_init();
    } else {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .compact()
            .try_init();
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let config = AppConfig::from_env_and_args()?;
    if cfg!(pilot_stub_dist) && config.dist_dir.is_none() {
        return Err(Box::new(
            pilot_gate::shared::embedded_spa::SpaError::MissingIndexHtml {
                hint: "frontend bundle missing at 'web/dist/index.html': run `npm --prefix web run build` and recompile (or pass `--dist-dir`)".to_string(),
            },
        ));
    }
    let spa = EmbeddedSpa::with_options(
        &config.admin_path,
        config.dist_dir.clone(),
        SpaRuntimeOptions {
            site_name: config.site_name.clone(),
            turnstile_site_key: config.turnstile_site_key.clone(),
        },
    )?;

    let db = DbPools::connect(&config.database_url).await?;
    db.run_migrations().await?;

    if let Err(err) = ensure_bootstrap_accounts(&config, &db).await {
        let _ = db.shutdown().await;
        return Err(Box::new(err));
    }

    if let Err(err) = ensure_dev_channels_and_pricings(&config, &db).await {
        let _ = db.shutdown().await;
        return Err(err.message.into());
    }

    let bind_addr = config.bind_addr;
    let admin_path = config.admin_path.clone();
    let dev_mode = config.dev;

    let state = match AppState::new(config, db.clone()) {
        Ok(state) => state,
        Err(err) => {
            let _ = db.shutdown().await;
            return Err(Box::new(err));
        }
    };
    let app = build_app_with_spa(state.clone(), spa);

    let listener = match tokio::net::TcpListener::bind(bind_addr).await {
        Ok(listener) => listener,
        Err(err) => {
            let _ = state.db.shutdown().await;
            return Err(Box::new(err));
        }
    };

    tracing::info!(
        %bind_addr,
        %admin_path,
        dev = dev_mode,
        "pilot-gate listening"
    );

    let maintenance_handle = spawn_maintenance_worker(state.clone());

    let serve_res = serve_with_bounded_shutdown(
        listener,
        app,
        state.clone(),
        wait_for_shutdown_signal(state.clone()),
        Duration::from_secs(10),
        Duration::from_secs(3),
    )
    .await;

    let _ = maintenance_handle.await;

    if let Err(err) = state.db.shutdown().await {
        tracing::warn!(error = %err, "sqlite shutdown checkpoint reported an error");
    } else {
        tracing::info!("sqlite pools checkpointed and closed cleanly");
    }

    serve_res?;
    Ok(())
}

async fn wait_for_shutdown_signal(state: AppState) {
    #[cfg(unix)]
    {
        let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate());
        match &mut sigterm {
            Ok(stream) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {},
                    _ = stream.recv() => {},
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }

    #[cfg(not(unix))]
    {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::warn!(error = %err, "failed to listen for ctrl_c signal");
        }
    }

    tracing::info!("shutdown signal received; flipping /healthz to 503 and draining connections");
    state.initiate_shutdown();
}
