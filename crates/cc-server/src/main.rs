use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use cc_publish::Services;
use cc_server::notes::{self, End};
use cc_server::{App, Clips, Config, Pace, Store, Uploads, connect_youtube};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;
use wstack_push::{Key, Push};

/// So often the numbers of the videos are read when nobody looks at them.
const READ_EVERY: Duration = Duration::from_hours(6);

/// The shortest pause between two questions about a video whose result is not known.
const ASK_AGAIN: Duration = Duration::from_mins(1);

const USAGE: &str = "cc-server                      the page, set by environment variables
cc-server connect-youtube [--port <port>] [--redirect <https address that leads to it>]
cc-server notes list           the open notes of the page, one JSON object on a line
cc-server notes wait [--timeout <seconds>]   the same, as soon as nobody has taken one of them;
                               ends with 3 when the time is over
cc-server notes take <id>
cc-server notes answer <id> --text-file <file>";

#[tokio::main]
async fn main() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Its output is read by a program, so no log is mixed into it.
    if let Some((command, rest)) = args.split_first()
        && command == "notes"
    {
        let command = notes::Command::read(rest).ok_or(USAGE)?;
        return Ok(
            match notes::run(&Config::data(var)?, command, &mut std::io::stdout()).await? {
                End::Done => ExitCode::SUCCESS,
                End::TimeIsOver => ExitCode::from(3),
            },
        );
    }
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
    match args.split_first() {
        None => serve().await?,
        Some((command, rest)) if command == "connect-youtube" => connect(rest).await?,
        Some(_) => return Err(USAGE.into()),
    }
    Ok(ExitCode::SUCCESS)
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

/// The services of the phones want to know whose server writes to them: the address of the page says
/// it. Without one there are no notifications.
fn push(config: &Config) -> Result<Option<Push>, Box<dyn std::error::Error>> {
    let contact = match (&config.stand_in, &config.address) {
        (Some(_), _) => "https://klipy.example",
        (None, Some(address)) => address,
        (None, None) => return Ok(None),
    };
    let push = Push::new(Key::open(&config.data.join("push.key"))?, contact)?;
    Ok(Some(match &config.stand_in {
        Some(base) => push.also(base),
        None => push,
    }))
}

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::read(var)?;
    let listener = TcpListener::bind(("127.0.0.1", config.port)).await?;
    let mut store = Store::open(&config.data)?;
    // The page, the presses and the plans do not need it.
    let push = push(&config).unwrap_or_else(|error| {
        tracing::error!(%error, "nobody gets notifications");
        None
    });
    let is_real = config.stand_in.is_none();
    let pace = if config.stand_in.is_some() { Pace::of_tests() } else { Pace::default() };
    let uploads = config.data.join("uploads");
    let uploads = Uploads::new(uploads, config.clips.clone(), config.encoder)?;
    if let Some(most) = config.most_a_day {
        store = store.with_most_a_day(most);
    }
    let services = Services::new(config.accounts, config.services)?;
    let app = App::new(
        config.door,
        Clips::new(config.clips),
        store,
        services,
        config.addresses,
        config.address,
        config.look_after,
    )?
    .with_clock(config.clock)
    .with_uploads(uploads);
    let app = match push {
        Some(push) => app.with_push(push, config.stand_in),
        None => app,
    };
    app.begin()?;
    app.begin_plans();
    if is_real {
        // In the browser tests it would end at any moment what another test is about.
        app.begin_asking(ASK_AGAIN);
    }
    app.begin_reading(READ_EVERY);
    app.begin_news(pace);
    // The store holds the lock of the folder, so the socket there is ours.
    let socket = notes::listen(&config.data);
    if let Err(error) = &socket {
        // The page is for the manager, and it does not need the socket.
        tracing::error!(%error, "no socket, so `cc-server notes` will not work");
    }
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
        done = axum::serve(listener, app.clone().router(&config.page)) => done?,
        done = async {
            match socket {
                Ok(socket) => axum::serve(socket, app.notes_router()).await,
                Err(_) => std::future::pending().await,
            }
        } => done?,
        // What was on its way is told as unknown at the next start, and the service is asked.
        () = stop => tracing::info!("stopping"),
    }
    Ok(())
}
