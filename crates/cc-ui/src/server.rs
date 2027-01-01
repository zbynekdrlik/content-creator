use cc_core::api::{Purpose, Upload};
use cc_core::stats::Statistics;
use cc_core::talk::{LookedReply, Replied, SendReply, Talk};
use cc_core::{Service, Text, api};
use futures_util::StreamExt as _;
use futures_util::future::{Either, select};
use gloo_net::http::{Request, Response};
use gloo_net::websocket::futures::WebSocket;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::window;
use serde::de::DeserializeOwned;
use web_sys::Blob;
use wstack_push::Device;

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

/// `fingerprint` is of the video that the person has watched, `seen_note` the newest note on the page.
pub async fn press(
    slug: &str,
    service: Service,
    seen: Text,
    fingerprint: String,
    seen_note: i64,
    knows_others: bool,
) -> Answer<api::Clip> {
    let at = format!("{}/publish", post(slug, service));
    give(Request::post(&at), &api::Press { seen, fingerprint, seen_note, knows_others }).await
}

/// As [`press`], at a time on the wall.
pub async fn plan(slug: &str, service: Service, plan: &api::MakePlan) -> Answer<api::Clip> {
    give(Request::post(&format!("{}/plan", post(slug, service))), plan).await
}

pub async fn move_plan(slug: &str, service: Service, shift: &api::MovePlan) -> Answer<api::Clip> {
    give(Request::post(&format!("{}/plan/move", post(slug, service))), shift).await
}

/// `plan` is the number of the one that the person was shown.
pub async fn cancel_plan(slug: &str, service: Service, plan: i64) -> Answer<api::Clip> {
    let to = format!("{}/plan/cancel", post(slug, service));
    give(Request::post(&to), &api::CancelPlan { plan }).await
}

/// Of this clip, or of all that are out.
pub async fn statistics(slug: Option<&str>) -> Answer<Statistics> {
    let at = match slug {
        Some(slug) => format!("/api/clips/{slug}/statistics"),
        None => "/api/statistics".into(),
    };
    read(Request::get(&at).send().await).await
}

pub async fn comments(slug: &str) -> Answer<Talk> {
    read(Request::get(&format!("/api/clips/{slug}/comments")).send().await).await
}

/// The server says after a minute at the latest that it does not know. Whoever hears nothing at all
/// may send the same press once more: the server knows it.
pub async fn reply(slug: &str, reply: &SendReply) -> Answer<Replied> {
    let at = format!("/api/clips/{slug}/comments/reply");
    let sent = std::pin::pin!(give(Request::post(&at), reply));
    match select(sent, TimeoutFuture::new(90_000)).await {
        Either::Left((answer, _)) => answer,
        Either::Right(_) => Err(SILENT.into()),
    }
}

/// What came of a press. This sends nothing.
pub async fn reply_came(slug: &str, key: &str) -> Answer<Replied> {
    read(Request::get(&format!("/api/clips/{slug}/comments/reply/{key}")).send().await).await
}

pub async fn looked_reply(slug: &str, looked: &LookedReply) -> Answer<()> {
    give(Request::post(&format!("/api/clips/{slug}/comments/looked")), looked).await
}

/// The address where the person lets us use an account at Google.
pub async fn connect(slug: &str, purpose: Purpose) -> Answer<String> {
    let request = Request::post("/api/connect/youtube");
    let about = api::Connect { clip: slug.into(), purpose };
    let answer = give::<api::Consent>(request, &about).await;
    answer.map(|consent| consent.address)
}

/// `attempt` is the one that the person was shown.
pub async fn take_back(slug: &str, service: Service, attempt: i64) -> Answer<api::Clip> {
    let at = format!("{}/take-back", post(slug, service));
    give(Request::post(&at), &api::TakeBack { attempt }).await
}

/// What is on the account and did not go out through this page.
pub async fn others(slug: &str, service: Service) -> Answer<Vec<api::Other>> {
    let at = format!("{}/others", post(slug, service));
    let sent = std::pin::pin!(Request::get(&at).send());
    match select(sent, TimeoutFuture::new(30_000)).await {
        Either::Left((answer, _)) => read(answer).await,
        Either::Right(_) => Err(SILENT.into()),
    }
}

/// The clip is out by another way.
pub async fn already(slug: &str, service: Service, attempt: i64) -> Answer<api::Clip> {
    let at = format!("{}/already", post(slug, service));
    give(Request::post(&at), &api::Already { attempt }).await
}

pub async fn looked(slug: &str, service: Service, looked: api::Looked) -> Answer<api::Clip> {
    give(Request::post(&format!("{}/looked", post(slug, service))), &looked).await
}

/// The server's key, for a browser that is turned on.
pub async fn notify_key() -> Option<String> {
    let key = read::<api::NotifyKey>(Request::get("/api/notifications").send().await).await;
    key.ok().map(|key| key.key)
}

pub async fn notify_on(device: Device) -> bool {
    give::<()>(Request::post("/api/notifications/on"), &device).await.is_ok()
}

pub async fn notify_off(endpoint: String) -> bool {
    let off = api::NotifyOff { endpoint };
    give::<()>(Request::post("/api/notifications/off"), &off).await.is_ok()
}

pub async fn begin_upload(what: &api::BeginUpload) -> Answer<Upload> {
    give(Request::post("/api/uploads"), what).await
}

/// One part, which begins at `from`.
pub async fn put_part(id: &str, from: u64, part: Blob) -> Answer<Upload> {
    match Request::put(&format!("/api/uploads/{id}?at={from}")).body(part) {
        Ok(request) => read(request.send().await).await,
        Err(error) => Err(error.to_string()),
    }
}

pub async fn upload(id: &str) -> Answer<Upload> {
    read(Request::get(&format!("/api/uploads/{id}")).send().await).await
}

pub async fn discard(slug: &str) -> Answer<()> {
    read(Request::post(&format!("/api/clips/{slug}/discard")).send().await).await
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
