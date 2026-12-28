use cc_publish::Services;
use cc_server::{App, Clips, Config, Store};
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let config = Config::read(|name| std::env::var(name).ok())?;
    // Before the database: a second server on the same port must not touch what the first one does.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", config.port)).await?;
    std::fs::create_dir_all(&config.data)?;
    let store = Store::open(&config.data.join("content-creator.db"))?;
    let services = Services::new(config.accounts, config.services)?;
    let app = App::new(config.door, Clips::new(config.clips), store, services, config.addresses)?;
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        port = config.port,
        "listening on 127.0.0.1"
    );

    let mut end = signal(SignalKind::terminate())?;
    let stop = async move {
        tokio::select! {
            _ = end.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
    };
    tokio::select! {
        done = axum::serve(listener, app.router(&config.page)) => done?,
        // What was on its way is told as unknown at the next start.
        () = stop => tracing::info!("stopping"),
    }
    Ok(())
}
