use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;
use tracing_subscriber::EnvFilter;

use atcs_rs::api;
use atcs_rs::config::{detect_project_root, load_settings};
use atcs_rs::sim::start_simulated_workers;
use atcs_rs::state::AppState;
use atcs_rs::worker::start_node_workers;

#[derive(Debug, Parser)]
#[command(name = "atcs-rs", version, about = "Smart ATCS Native Rust Server")]
struct Cli {
    #[arg(long, default_value = "0.0.0.0")]
    host: String,
    #[arg(long, default_value_t = 8000)]
    port: u16,
    #[arg(long)]
    root: Option<PathBuf>,
    #[arg(long)]
    multi: bool,
    #[arg(long)]
    api: bool,
    #[arg(long)]
    no_workers: bool,
    #[arg(long)]
    simulate: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let project_root = detect_project_root(cli.root);

    let env_path = project_root.join(".env");
    if env_path.exists() {
        let _ = dotenvy::from_path(&env_path);
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let settings = load_settings(&project_root.join("config").join("settings.yaml"))
        .unwrap_or_default();
    let api_key = std::env::var("ATCS_API_KEY").ok();
    let state = if cli.simulate {
        AppState::new_simulated(
            project_root.clone(),
            &settings.persistence.stats_file,
            api_key,
        )
    } else {
        AppState::new(
            project_root.clone(),
            &settings.persistence.stats_file,
            api_key,
        )
    };
    state.seed_from_daily_stats().await;

    if cli.simulate && !cli.no_workers {
        start_simulated_workers(state.clone(), settings);
    } else if cli.multi && !cli.no_workers {
        start_node_workers(state.clone(), settings);
    }

    let app = api::router(state.clone());
    let addr: SocketAddr = format!("{}:{}", cli.host, cli.port).parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;

    tracing::info!(
        "atcs-rs listening on http://{} (root={}, multi={}, api={}, no_workers={}, simulate={})",
        addr,
        project_root.display(),
        cli.multi,
        cli.api,
        cli.no_workers,
        cli.simulate
    );

    let shutdown_notify = state.inner.shutdown_notify.clone();
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("Ctrl+C received, shutting down");
            }
            _ = shutdown_notify.notified() => {
                tracing::info!("Shutdown API requested, shutting down");
            }
        }
    })
    .await?;

    Ok(())
}
