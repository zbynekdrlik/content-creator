use cc_core::{Service, Text, api};
use futures_util::StreamExt as _;
use futures_util::future::{Either, select};
use gloo_net::http::{Request, Response};
use gloo_net::websocket::futures::WebSocket;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::window;
use serde::de::DeserializeOwned;

/// With words for the person when it goes wrong.
type Answer<T> = Result<T, String>;

/// When the login has ended, Cloudflare answers with its own page, which a script may not read.
pub const SILENT: &str = "Server neodpovedá alebo vypršalo prihlásenie. Načítajte stránku znova.";

async fn read<T: DeserializeOwned>(sent: Result<Response, gloo_net::Error>) -> Answer<T> {
    let answer = sent.map_err(|_| SILENT.to_owned())?;
    if answer.ok() {
        return answer.json().await.map_err(|_| SILENT.to_owned());
    }
    let error = answer.json::<api::Error>().await;
    Err(error.unwrap_or(api::Error::Server).words())
}

async fn give<T: DeserializeOwned>(
    request: gloo_net::http::RequestBuilder,
    body: &impl serde::Serialize,
) -> Answer<T> {
    match request.json(body) {
        Ok(request) => read(request.send().await).await,
        Err(error) => Err(error.to_string()),
    }
}

pub async fn status() -> Answer<api::Status> {
    read(Request::get("/api/status").send().await).await
}

pub async fn clips() -> Answer<api::Clips> {
    read(Request::get("/api/clips").send().await).await
}

fn post(slug: &str, service: Service) -> String {
    format!("/api/clips/{slug}/{}", service.key())
}

pub async fn save(slug: &str, service: Service, seen: Text, text: Text) -> Answer<api::Clip> {
    give(Request::put(&post(slug, service)), &api::Save { seen, text }).await
}

/// On a bad connection a browser may wait for minutes. Longer than this a person does not.
const PATIENCE: u32 = 20_000;

/// Without an answer the note may have arrived, and may be sent once more: the server keeps it once.
pub async fn send_note(slug: &str, note: &api::SendNote) -> Answer<api::Clip> {
    let at = format!("/api/clips/{slug}/notes");
    let sent = std::pin::pin!(give(Request::post(&at), note));
    match select(sent, TimeoutFuture::new(PATIENCE)).await {
        Either::Left((answer, _)) => answer,
        Either::Right(_) => Err(SILENT.into()),
    }
}

/// `fingerprint` is of the video that the person has watched.
pub async fn press(
    slug: &str,
    service: Service,
    seen: Text,
    fingerprint: String,
) -> Answer<api::Clip> {
    let at = format!("{}/publish", post(slug, service));
    give(Request::post(&at), &api::Press { seen, fingerprint }).await
}

/// The address where the person lets us upload to YouTube.
pub async fn connect(slug: &str) -> Answer<String> {
    let request = Request::post("/api/connect/youtube");
    let answer = give::<api::Consent>(request, &api::Connect { clip: slug.into() }).await;
    answer.map(|consent| consent.address)
}

/// `attempt` is the one that the person was shown.
pub async fn take_back(slug: &str, service: Service, attempt: i64) -> Answer<api::Clip> {
    let at = format!("{}/take-back", post(slug, service));
    give(Request::post(&at), &api::TakeBack { attempt }).await
}

pub async fn looked(slug: &str, service: Service, looked: api::Looked) -> Answer<api::Clip> {
    give(Request::post(&format!("{}/looked", post(slug, service))), &looked).await
}

/// Loads now, at every change that the server tells of, and after every break of the connection.
pub async fn follow<L: Future<Output = ()>>(load: impl Fn() -> L) {
    let at = window().location();
    let (scheme, host) = (at.protocol().unwrap_or_default(), at.host().unwrap_or_default());
    let scheme = if scheme == "https:" { "wss" } else { "ws" };
    loop {
        // First the socket, then the look: so no change falls between the two.
        let socket = WebSocket::open(&format!("{scheme}://{host}/api/changes"));
        load().await;
        if let Ok(mut socket) = socket {
            while let Some(Ok(_)) = socket.next().await {
                load().await;
            }
        }
        TimeoutFuture::new(3000).await;
    }
}
