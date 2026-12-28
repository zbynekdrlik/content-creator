use std::path::Path;

use cc_publish::Services;
use cc_server::{App, Clips, Config, Store, connect_youtube};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

const USAGE: &str = "cc-server                      the page, set by environment variables
cc-server connect-youtube [--port <port>] [--redirect <https address that leads to it>]";

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        None => serve().await,
        Some((command, rest)) if command == "connect-youtube" => connect(rest).await,
        Some(_) => Err(USAGE.into()),
    }
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

async fn connect(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let (mut port, mut redirect) = (0, None);
    for pair in args.chunks(2) {
        match pair {
            [name, value] if name == "--port" => port = value.parse()?,
            [name, value] if name == "--redirect" => redirect = Some(value.clone()),
            _ => return Err(USAGE.into()),
        }
    }
    let accounts = var("CC_ACCOUNTS").ok_or("CC_ACCOUNTS is not set")?;
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let say = |address: &str| println!("Otvorte túto adresu a povoľte nahrávanie:\n\n{address}\n");
    connect_youtube(Path::new(&accounts), Config::services(var)?, listener, redirect, say).await?;
    println!("Účet YouTube je pripojený.");
    Ok(())
}

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::read(var)?;
    let listener = TcpListener::bind(("127.0.0.1", config.port)).await?;
    let store = Store::open(&config.data)?;
    let services = Services::new(config.accounts, config.services)?;
    let app = App::new(
        config.door,
        Clips::new(config.clips),
        store,
        services,
        config.addresses,
        config.look_after,
    );
    app.begin()?;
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
        // What was on its way is told as unknown at the next start, and the service is asked.
        () = stop => tracing::info!("stopping"),
    }
    Ok(())
}
