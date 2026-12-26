use mnemosyne_server::config::Config;
use mnemosyne_server::error::ServerError;
use mnemosyne_server::{AppState, build_router, connect_and_migrate};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), ServerError> {
    dotenvy::dotenv().ok();

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = Config::from_env()?;
    let pool = connect_and_migrate(&config.database_url).await?;
    let app = build_router(AppState { pool });

    let listener = TcpListener::bind(&config.bind_addr).await?;
    tracing::info!(addr = %config.bind_addr, "mnemosyne-server listening");

    axum::serve(listener, app).await?;
    Ok(())
}
