//! The calls of the services that `cc-publish` makes, as their documentation describes
//! them (the addresses are in `cc-publish`). It is strict: a call that is not as described gets
//! the refusal that the service would give, and nothing counts as published.
//!
//! `POST /fake/{service}/{mode}` says how a service behaves, `GET /fake/published` what is out.

use std::collections::BTreeMap;
use std::path::Path as FilePath;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use aws_lc_rs::digest::{SHA256, digest};
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Form, FromRequest as _, MatchedPath, Path, Query, State};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use jiff::Timestamp;
use jiff::civil::Date;
use serde_json::{Value, json};
use wstack_push::{Device, Note, Phone};

/// How a service behaves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Good,
    /// It takes two seconds.
    Slow,
    /// It does not want the video.
    Refuse,
    /// The login does not count any more.
    LoggedOut,
    /// The video is out, but the connection breaks before the answer, and nobody tells later.
    Lost,
    /// The connection breaks before the answer, but the service tells when it is asked again.
    LostButTold,
    /// The login may do more than publish.
    TooMuch,
    /// The same, and it takes a second to say so.
    SlowTooMuch,
    /// Instagram stumbles once at each step and goes on.
    Stutter,
    /// Instagram puts the video out, says that it was not ready, and tells the truth a little later.
    NotReadyButOut,
    /// The service does not say what the login may do.
    NoScopes,
    /// The connection breaks when half of the video is there.
    Half,
    /// The service takes the video and does not do quite what was asked.
    Partly,
    /// Instagram and Facebook put the video out and answer with an error; the status tells the truth.
    ErrorButOut,
    /// The same, and the status does not tell either.
    ErrorAndLost,
    /// TikTok's video is out, and its address is not known.
    NoAddress,
    /// YouTube has every byte and the video is out, but it says 308 until it is asked again.
    Whole,
    /// YouTube has every byte and says only 308, for ever.
    WholeAndLost,
    /// The same, and it takes twelve seconds to say so. Not in `ALL`, for the sake of time.
    SlowLook,

    // These are only for what reads YouTube, `youtube-read` and `youtube-comments`, and are not in
    // `ALL`, which is for publishing.
    /// The questions of the day are used up.
    Quota,
    /// The application may not ask this service.
    NotEnabled,
    /// Every video is on another channel.
    OtherChannel,
    /// No video is shown.
    Missing,
    /// Every video is private.
    Private,
    /// The days are not given, and the present numbers are.
    NoDays,
    /// The likes are hidden, and nobody can write a comment.
    Off,
    /// The account has no channel.
    NoChannel,
    /// An answer to a comment gets a fault of the service, and is not out.
    Broken,
    /// An answer to a comment takes six seconds.
    SlowInsert,
    /// Every video went out five days ago.
    Young,
    /// The person has not allowed all that was asked for.
    NotAll,
    /// There is nothing yet.
    Empty,

    /// Somebody has put out a video on TikTok by hand. Without this its list is empty. Not in `ALL`.
    ByHand,
    /// The same with eleven videos more, the first of which has no address.
    ManyByHand,
}

impl Mode {
    pub const ALL: [Self; 17] = [
        Self::SlowTooMuch,
        Self::NotReadyButOut,
        Self::NoScopes,
        Self::Good,
        Self::Slow,
        Self::Refuse,
        Self::LoggedOut,
        Self::Lost,
        Self::LostButTold,
        Self::TooMuch,
        Self::Stutter,
        Self::Half,
        Self::Partly,
        Self::ErrorButOut,
        Self::ErrorAndLost,
        Self::Whole,
        Self::WholeAndLost,
    ];

    const fn is_too_much(self) -> bool {
        matches!(self, Self::TooMuch | Self::SlowTooMuch)
    }

    fn from_key(key: &str) -> Option<Self> {
        Some(match key {
            "good" => Self::Good,
            "slow" => Self::Slow,
            "refuse" => Self::Refuse,
            "logged-out" => Self::LoggedOut,
            "lost" => Self::Lost,
            "lost-but-told" => Self::LostButTold,
            "half" => Self::Half,
            "not-ready-but-out" => Self::NotReadyButOut,
            "no-scopes" => Self::NoScopes,
            "too-much" => Self::TooMuch,
            "slow-too-much" => Self::SlowTooMuch,
            "stutter" => Self::Stutter,
            "partly" => Self::Partly,
            "error-but-out" => Self::ErrorButOut,
            "error-and-lost" => Self::ErrorAndLost,
            "whole" => Self::Whole,
            "whole-and-lost" => Self::WholeAndLost,
            "slow-look" => Self::SlowLook,
            "quota" => Self::Quota,
            "not-enabled" => Self::NotEnabled,
            "other-channel" => Self::OtherChannel,
            "missing" => Self::Missing,
            "private" => Self::Private,
            "no-days" => Self::NoDays,
            "off" => Self::Off,
            "no-channel" => Self::NoChannel,
            "broken" => Self::Broken,
            "slow-insert" => Self::SlowInsert,
            "young" => Self::Young,
            "not-all" => Self::NotAll,
            "empty" => Self::Empty,
            "by-hand" => Self::ByHand,
            "many-by-hand" => Self::ManyByHand,
            "no-address" => Self::NoAddress,
            _ => return None,
        })
    }
}

/// Something that is out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Published {
    pub service: &'static str,
    pub title: String,
    pub text: String,
    pub bytes: Vec<u8>,
}

#[derive(Default)]
struct Upload {
    title: String,
    text: String,
    size: usize,
    bytes: Vec<u8>,
    /// Who may see it on YouTube.
    privacy: String,
    is_out: bool,
    /// Where it is out.
    on: &'static str,
    looks: usize,
    presses: usize,
}

#[derive(Default)]
struct Inner {
    modes: BTreeMap<String, Mode>,
    uploads: Vec<Upload>,
    published: Vec<Published>,
    replies: Vec<Reply>,
    /// How long a call takes, by its name in `calls`.
    delays: BTreeMap<String, Duration>,
    /// Every call, as "GET /graph/{node}".
    calls: Vec<String>,
    /// What Google was asked at each consent, by its challenge: where the person goes back to, and
    /// the permissions.
    consents: BTreeMap<String, (String, String)>,
    /// Phones that get notifications, by the name in their address, with what they have got.
    phones: BTreeMap<String, (Phone, Vec<Note>)>,
    /// What the service of the phones answers, when it is not 201.
    phones_answer: Option<StatusCode>,
}

#[derive(Clone, Default)]
pub struct Fake(Arc<Mutex<Inner>>);

const TOKEN: &str = "fake-access";
const APP: &str = "fake-app";
const APP_WORD: &str = "fake-app-word";
const ACCOUNT: &str = "1789";
/// The other page on Facebook.
const ACCOUNT_2: &str = "1790";

/// A login to YouTube that may do more than publish; [`Mode::TooMuch`] makes every login so.
pub const WIDE_LOGIN: &str = "fake-refresh-wide";
/// The login that only reads YouTube, and its token.
const READ_LOGIN: &str = "fake-refresh-read";
const READ_TOKEN: &str = "fake-access-read";
/// The login for the comments, and its token.
const COMMENT_LOGIN: &str = "fake-refresh-comments";
const COMMENT_TOKEN: &str = "fake-access-comments";
const YOUTUBE_READ: &str = "https://www.googleapis.com/auth/youtube.readonly https://www.googleapis.com/auth/yt-analytics.readonly";

/// Its token.
const WIDE: &str = "fake-access-wide";
/// More than `youtube.upload`.
const YOUTUBE_MORE: &str = "https://www.googleapis.com/auth/youtube.force-ssl";

/// The login that is given the `number`th time.
fn login(number: usize) -> String {
    format!("fake-refresh-{number}")
}

/// Writes the logins that this fake knows. They are no secrets: nobody else takes them.
///
/// # Errors
/// When the folder cannot be written.
pub fn connect(folder: &FilePath) -> std::io::Result<()> {
    let app = |key: &str| json!({ key: APP, "client_secret": APP_WORD, "refresh_token": login(0) });
    std::fs::create_dir_all(folder)?;
    std::fs::write(folder.join("youtube.json"), app("client_id").to_string())?;
    let zernio = json!({ "account_id": ACCOUNT, "api_key": TOKEN });
    std::fs::write(folder.join("tiktok.json"), zernio.to_string())?;
    let meta = json!({ "account_id": ACCOUNT, "access_token": TOKEN,
        "app_id": APP, "app_secret": APP_WORD });
    std::fs::write(folder.join("instagram.json"), meta.to_string())?;
    for (service, page) in PAGES {
        let meta = json!({ "account_id": page, "access_token": format!("{TOKEN}-{service}"),
            "app_id": APP, "app_secret": APP_WORD });
        std::fs::write(folder.join(format!("{service}.json")), meta.to_string())?;
    }
    Ok(())
}

/// Writes the login that only reads YouTube.
///
/// # Errors
/// When the folder cannot be written.
pub fn connect_reading(folder: &FilePath) -> std::io::Result<()> {
    let app = json!({ "client_id": APP, "client_secret": APP_WORD, "refresh_token": READ_LOGIN });
    std::fs::write(folder.join("youtube-read.json"), app.to_string())
}

/// Writes the login for the comments.
///
/// # Errors
/// When the folder cannot be written.
pub fn connect_comments(folder: &FilePath) -> std::io::Result<()> {
    let app =
        json!({ "client_id": APP, "client_secret": APP_WORD, "refresh_token": COMMENT_LOGIN });
    std::fs::write(folder.join("youtube-comments.json"), app.to_string())
}

/// A file that begins like an MP4 of so many seconds and goes on with bytes that show when a part
/// is missing, comes twice, or is in another place.
#[must_use]
pub fn video(seconds: u32, size: usize) -> Vec<u8> {
    let mut head = [0; 100];
    head[12..16].copy_from_slice(&1000_u32.to_be_bytes());
    head[16..20].copy_from_slice(&(seconds * 1000).to_be_bytes());
    let boxed = |name: &[u8; 4], content: &[u8]| {
        let size = u32::try_from(content.len() + 8).unwrap_or_default();
        [&size.to_be_bytes(), name, content].concat()
    };
    let mut file = boxed(b"ftyp", b"isom\0\0\0\0");
    file.extend(boxed(b"moov", &boxed(b"mvhd", &head)));
    let rest = size.saturating_sub(file.len() + 8);
    let bytes: Vec<u8> = (0_u8..251).cycle().take(rest).collect();
    file.extend(boxed(b"mdat", &bytes));
    file
}

/// Writes the application that this fake's Google knows, as Google gives it for download.
///
/// # Errors
/// When the folder cannot be written.
pub fn give_client(folder: &FilePath) -> std::io::Result<()> {
    let app = json!({ "web": { "client_id": APP, "client_secret": APP_WORD } });
    std::fs::write(folder.join("youtube-client.json"), app.to_string())
}

/// Ends the connection with no answer, without the words of a real panic.
fn hang_up() -> Response {
    std::panic::resume_unwind(Box::new("the fake hangs up"))
}

fn token_in<'a>(headers: &'a HeaderMap, kind: &str) -> Option<&'a str> {
    let given = headers.get(header::AUTHORIZATION).and_then(|given| given.to_str().ok());
    given.and_then(|given| given.strip_prefix(kind)?.strip_prefix(' '))
}

fn is_in(headers: &HeaderMap, kind: &str) -> bool {
    token_in(headers, kind) == Some(TOKEN) || page_in(headers, kind).is_some()
}

/// The pages on Facebook, each with a token of its own: `<TOKEN>-<service>`.
const PAGES: [(&str, &str); 2] = [("facebook", ACCOUNT), ("facebook2", ACCOUNT_2)];

/// Which page the token is of: its service and its number.
fn page_in(headers: &HeaderMap, kind: &str) -> Option<(&'static str, &'static str)> {
    let of = token_in(headers, kind)?.strip_prefix(TOKEN)?.strip_prefix('-')?;
    PAGES.into_iter().find(|(service, _)| *service == of)
}

fn text_of<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or_default()
}

/// "bytes 0-9/100"
fn range(headers: &HeaderMap) -> Option<(usize, usize, usize)> {
    let (part, size) = text_of(headers, "content-range").strip_prefix("bytes ")?.split_once('/')?;
    let (first, last) = part.split_once('-')?;
    Some((first.parse().ok()?, last.parse().ok()?, size.parse().ok()?))
}

fn refusal(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

impl Fake {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every call that came, whether we know it or not.
    #[must_use]
    pub fn calls(&self) -> Vec<String> {
        self.inner().calls.clone()
    }

    pub fn behave(&self, service: &str, mode: Mode) {
        self.inner().modes.insert(service.into(), mode);
    }

    /// Makes one call slow, as "GET /graph/{node}".
    pub fn delay(&self, call: &str, by: Duration) {
        self.inner().delays.insert(call.into(), by);
    }

    #[must_use]
    pub fn published(&self) -> Vec<Published> {
        self.inner().published.clone()
    }

    /// The answers to comments that are out.
    #[must_use]
    pub fn replies(&self) -> Vec<Reply> {
        self.inner().replies.clone()
    }

    async fn mode(&self, service: &str) -> Mode {
        let mode = self.inner().modes.get(service).copied().unwrap_or_default();
        if matches!(mode, Mode::Slow | Mode::SlowTooMuch) {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        mode
    }

    fn begin(&self, upload: Upload) -> usize {
        let mut inner = self.inner();
        inner.uploads.push(upload);
        inner.uploads.len() - 1
    }

    fn put_out(&self, service: &'static str, id: usize) {
        let mut inner = self.inner();
        let Some(upload) = inner.uploads.get_mut(id) else { return };
        upload.is_out = true;
        upload.on = service;
        let (title, text) = (upload.title.clone(), upload.text.clone());
        let bytes = upload.bytes.clone();
        inner.published.push(Published { service, title, text, bytes });
    }

    /// How many bytes are there, of how many, and whether it is out.
    fn how_far(&self, id: usize) -> Option<(usize, usize, bool)> {
        self.inner().uploads.get(id).map(|u| (u.bytes.len(), u.size, u.is_out))
    }

    fn count(&self, id: usize, what: fn(&mut Upload) -> &mut usize) -> usize {
        self.inner().uploads.get_mut(id).map_or(0, |upload| {
            let count = what(upload);
            *count += 1;
            *count
        })
    }

    fn take(&self, id: usize, bytes: &[u8]) {
        if let Some(upload) = self.inner().uploads.get_mut(id) {
            upload.bytes.extend_from_slice(bytes);
        }
    }

    /// A new phone at the service of phones, which is this fake at `base`.
    ///
    /// # Panics
    /// When the computer gives no random numbers.
    pub fn phone(&self, base: &str, name: &str) -> Device {
        let phone = Phone::new(&format!("{base}/push/{name}"));
        let device = phone.device();
        self.inner().phones.insert(name.into(), (phone, Vec::new()));
        device
    }

    /// What a phone has got.
    #[must_use]
    pub fn notes(&self, name: &str) -> Vec<Note> {
        self.inner().phones.get(name).map(|(_, notes)| notes.clone()).unwrap_or_default()
    }

    /// From now on the service of the phones takes nothing and answers this.
    pub fn refuse_phones(&self, answer: Option<StatusCode>) {
        self.inner().phones_answer = answer;
    }

    pub fn router(self) -> Router {
        Router::new()
            .route("/google/consent", get(google_consent))
            .route("/google/token", post(google_login))
            .route("/google/tokeninfo", post(google_told))
            .route("/graph/debug_token", get(meta_told))
            .route("/youtube/upload/youtube/v3/videos", post(youtube_begin))
            .route("/youtube/session/{id}", put(youtube_bytes))
            .route("/youtube-data/youtube/v3/channels", get(youtube_channel))
            .route("/youtube-data/youtube/v3/videos", get(youtube_now))
            .route("/youtube-data/youtube/v3/commentThreads", get(youtube_threads))
            .route("/youtube-data/youtube/v3/comments", get(youtube_replies).post(youtube_reply))
            .route("/youtube-analytics/v2/reports", get(youtube_days))
            .route("/graph/{node}/media", post(instagram_begin))
            .route("/graph/{node}/media_publish", post(instagram_publish))
            .route("/graph/{node}", get(instagram_look))
            .route("/graph/{node}/video_reels", post(facebook_begin_or_end))
            .route("/rupload/facebook/{id}", post(facebook_bytes))
            .route("/zernio/accounts/{id}", get(zernio_account))
            .route("/zernio/accounts/{id}/posts", get(zernio_videos))
            .route("/zernio/posts", post(zernio_begin))
            .route("/zernio/posts/{id}", get(zernio_look).patch(zernio_publish))
            .route("/push/{name}", post(push))
            .fallback(unknown)
            .route_layer(from_fn_with_state(self.clone(), record))
            .route("/fake/published", get(told))
            .route("/fake/replies", get(told_replies))
            .route("/fake/phone/{name}", get(told_phone).post(new_phone))
            .route("/fake/{service}/{mode}", post(told_to))
            .layer(DefaultBodyLimit::disable())
            .with_state(self)
    }
}

async fn record(State(fake): State<Fake>, request: Request<Body>, next: Next) -> Response {
    let path = request.extensions().get::<MatchedPath>().map_or("?", MatchedPath::as_str);
    let call = format!("{} {path}", request.method());
    let delay = fake.inner().delays.get(&call).copied();
    fake.inner().calls.push(call);
    if let Some(delay) = delay {
        tokio::time::sleep(delay).await;
    }
    next.run(request).await
}

/// A call that no client of ours should make.
async fn unknown(State(fake): State<Fake>, request: Request<Body>) -> StatusCode {
    let call = format!("unknown: {} {}", request.method(), request.uri().path());
    fake.inner().calls.push(call);
    StatusCode::NOT_FOUND
}

async fn told_to(
    State(fake): State<Fake>,
    Path((service, mode)): Path<(String, String)>,
) -> StatusCode {
    match Mode::from_key(&mode) {
        Some(mode) => {
            fake.behave(&service, mode);
            StatusCode::NO_CONTENT
        }
        None => StatusCode::BAD_REQUEST,
    }
}

async fn told(State(fake): State<Fake>) -> Json<Value> {
    let one = |p: Published| json!({ "service": p.service, "title": p.title, "text": p.text, "size": p.bytes.len() });
    Json(fake.published().into_iter().map(one).collect())
}

/// The service that a browser's maker has for notifications.
async fn push(State(fake): State<Fake>, Path(name): Path<String>, body: Bytes) -> StatusCode {
    let mut inner = fake.inner();
    if let Some(answer) = inner.phones_answer {
        return answer;
    }
    let Some((phone, notes)) = inner.phones.get_mut(&name) else { return StatusCode::GONE };
    let Some(note) = phone.read(&body) else { return StatusCode::BAD_REQUEST };
    notes.push(note);
    StatusCode::CREATED
}

/// Makes a phone, and answers what its browser would give to a page.
async fn new_phone(
    State(fake): State<Fake>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Json<Device> {
    let host = headers.get(header::HOST).and_then(|host| host.to_str().ok()).unwrap_or_default();
    Json(fake.phone(&format!("http://{host}"), &name))
}

async fn told_phone(State(fake): State<Fake>, Path(name): Path<String>) -> Json<Vec<Note>> {
    Json(fake.notes(&name))
}

async fn told_replies(State(fake): State<Fake>) -> Json<Value> {
    let one = |reply: Reply| json!({ "parent": reply.parent, "text": reply.text });
    Json(fake.replies().into_iter().map(one).collect())
}

type Fields = Form<BTreeMap<String, String>>;

fn is_refresh(form: &BTreeMap<String, String>, key: &str) -> bool {
    form.get(key).is_some_and(|app| app == APP)
        && form.get("client_secret").is_some_and(|word| word == APP_WORD)
        && form.get("grant_type").is_some_and(|grant| grant == "refresh_token")
}

/// The page where a person says yes, which this one does at once.
async fn google_consent(
    State(fake): State<Fake>,
    Query(query): Query<BTreeMap<String, String>>,
) -> Response {
    let get = |name: &str| query.get(name).map(String::as_str).unwrap_or_default();
    let is_right = get("client_id") == APP
        && get("response_type") == "code"
        && get("code_challenge_method") == "S256"
        && get("access_type") == "offline"
        && [YOUTUBE_UPLOAD, YOUTUBE_READ, YOUTUBE_MORE].contains(&get("scope"));
    if !is_right {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let asked = (get("redirect_uri").into(), get("scope").into());
    fake.inner().consents.insert(get("code_challenge").into(), asked);
    // The person says no.
    let is_no = fake.mode("google").await == Mode::Refuse;
    let said = if is_no { "error=access_denied" } else { "code=fake-code&scope=x" };
    let to = format!("{}?state={}&{said}", get("redirect_uri"), get("state"));
    (StatusCode::FOUND, [(header::LOCATION, to)]).into_response()
}

fn google_code(fake: &Fake, form: &BTreeMap<String, String>) -> Response {
    let get = |name: &str| form.get(name).map(String::as_str).unwrap_or_default();
    let hash = digest(&SHA256, get("code_verifier").as_bytes());
    let asked = fake.inner().consents.get(&BASE64_URL_SAFE_NO_PAD.encode(hash)).cloned();
    let scope = asked.filter(|(to, _)| to == get("redirect_uri")).map(|(_, scope)| scope);
    let is_right =
        get("code") == "fake-code" && get("client_secret") == APP_WORD && scope.is_some();
    if !is_right {
        return refusal(StatusCode::BAD_REQUEST, json!({ "error": "invalid_grant" }));
    }
    let (access, refresh) = match scope.as_deref() {
        Some(YOUTUBE_READ) => (READ_TOKEN, READ_LOGIN.to_owned()),
        Some(YOUTUBE_MORE) => (COMMENT_TOKEN, COMMENT_LOGIN.to_owned()),
        _ => (TOKEN, login(0)),
    };
    Json(json!({ "access_token": access, "refresh_token": refresh, "expires_in": 3599 }))
        .into_response()
}

const YOUTUBE_UPLOAD: &str = "https://www.googleapis.com/auth/youtube.upload";

/// Of a login that does not publish: how it is called here, and what it may do.
fn own(token: &str) -> Option<(&'static str, &'static str)> {
    match token {
        READ_TOKEN => Some(("youtube-read", YOUTUBE_READ)),
        COMMENT_TOKEN => Some(("youtube-comments", YOUTUBE_MORE)),
        _ => None,
    }
}

async fn google_told(State(fake): State<Fake>, Form(form): Fields) -> Response {
    let token = form.get("access_token").map(String::as_str).unwrap_or_default();
    if let Some((service, scopes)) = own(token) {
        let scope = match fake.mode(service).await {
            Mode::NoScopes => return Json(json!({ "expires_in": "3568" })).into_response(),
            Mode::TooMuch => format!("{scopes} https://www.googleapis.com/auth/youtube"),
            // The person has let us do only a part of it.
            Mode::NotAll => "https://www.googleapis.com/auth/youtube.readonly".into(),
            _ => scopes.into(),
        };
        return Json(json!({ "scope": scope, "expires_in": "3568" })).into_response();
    }
    if ![TOKEN, WIDE].contains(&token) {
        return refusal(StatusCode::BAD_REQUEST, json!({ "error": "invalid_token" }));
    }
    if fake.mode("youtube").await == Mode::NoScopes {
        return Json(json!({ "expires_in": "3568" })).into_response();
    }
    let is_more = fake.mode("youtube").await.is_too_much() || token == WIDE;
    let scope =
        if is_more { [YOUTUBE_UPLOAD, YOUTUBE_MORE].join(" ") } else { YOUTUBE_UPLOAD.into() };
    Json(json!({ "scope": scope, "expires_in": "3568" })).into_response()
}

/// Instagram and Facebook have the same token here, so it may what both need, by their modes.
const GRANTED_BY_META: [&str; 16] = [
    "instagram_basic",
    "instagram_branded_content_ads_brand",
    "instagram_branded_content_brand",
    "instagram_content_publish",
    "instagram_manage_comments",
    "instagram_manage_insights",
    "instagram_manage_messages",
    "instagram_shopping_tag_products",
    "pages_manage_engagement",
    "pages_manage_metadata",
    "pages_manage_posts",
    "pages_read_engagement",
    "pages_read_user_content",
    "pages_show_list",
    "public_profile",
    "read_insights",
];

async fn meta_told(
    State(fake): State<Fake>,
    Query(query): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let of_app = format!("Bearer {APP}|{APP_WORD}");
    if headers.get(header::AUTHORIZATION).is_none_or(|given| *given != *of_app) {
        return graph_error(190, "no token of the application");
    }
    let Some(service) = query.get("input_token").and_then(|token| token.strip_prefix(TOKEN)) else {
        return graph_error(100, "no such token");
    };
    // One login of a system user for both, with what the real one had on 29.12.2026.
    let service = service.strip_prefix('-').unwrap_or("instagram");
    let mut scopes = GRANTED_BY_META.to_vec();
    let mode = fake.mode(service).await;
    if mode.is_too_much() {
        scopes.push("instagram_manage_contents");
    }
    let is_valid = mode != Mode::LoggedOut;
    if mode == Mode::NoScopes {
        return Json(json!({ "data": { "is_valid": true } })).into_response();
    }
    Json(json!({ "data": { "is_valid": is_valid, "scopes": scopes } })).into_response()
}

async fn google_login(State(fake): State<Fake>, Form(form): Fields) -> Response {
    if form.get("grant_type").is_some_and(|grant| grant == "authorization_code") {
        return google_code(&fake, &form);
    }
    let of = match form.get("refresh_token").map(String::as_str) {
        Some(READ_LOGIN) => Some(("youtube-read", READ_TOKEN)),
        Some(COMMENT_LOGIN) => Some(("youtube-comments", COMMENT_TOKEN)),
        _ => None,
    };
    if let Some((service, token)) = of {
        if fake.mode(service).await == Mode::LoggedOut || !is_refresh(&form, "client_id") {
            let told = json!({ "error": "invalid_grant", "about": form });
            return refusal(StatusCode::BAD_REQUEST, told);
        }
        return Json(json!({ "access_token": token, "expires_in": 3599 })).into_response();
    }
    let is_wide = form.get("refresh_token").is_some_and(|token| token == WIDE_LOGIN);
    let is_known = is_wide || form.get("refresh_token").is_some_and(|token| *token == login(0));
    if fake.mode("youtube").await == Mode::LoggedOut || !is_known || !is_refresh(&form, "client_id")
    {
        return refusal(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_grant", "about": form }),
        );
    }
    let token = if is_wide { WIDE } else { TOKEN };
    Json(json!({ "access_token": token, "expires_in": 3599, "token_type": "Bearer" }))
        .into_response()
}

async fn youtube_begin(
    State(fake): State<Fake>,
    Query(query): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
    Json(about): Json<Value>,
) -> Response {
    if !is_in(&headers, "Bearer") {
        return refusal(StatusCode::UNAUTHORIZED, json!({ "error": { "code": 401 } }));
    }
    let size = text_of(&headers, "x-upload-content-length").parse().unwrap_or(0);
    let privacy = about["status"]["privacyStatus"].as_str().unwrap_or_default();
    let is_right = query.get("uploadType").is_some_and(|kind| kind == "resumable")
        && query.get("part").is_some_and(|part| part == "snippet,status")
        && text_of(&headers, "x-upload-content-type") == "video/mp4"
        && ["public", "unlisted", "private"].contains(&privacy)
        && size > 0;
    if !is_right || fake.mode("youtube").await == Mode::Refuse {
        return refusal(
            StatusCode::BAD_REQUEST,
            json!({ "error": { "code": 400, "message": format!("invalid, {}", text_of(&headers, "authorization")) } }),
        );
    }
    let title = about["snippet"]["title"].as_str().unwrap_or_default().into();
    let text = about["snippet"]["description"].as_str().unwrap_or_default().into();
    let privacy = privacy.into();
    let id = fake.begin(Upload { title, text, size, privacy, ..Upload::default() });
    let host = text_of(&headers, "host");
    [(header::LOCATION, format!("http://{host}/youtube/session/{id}"))].into_response()
}

fn youtube_video(id: usize, privacy: &str) -> Response {
    let status = json!({ "uploadStatus": "uploaded", "privacyStatus": privacy });
    (StatusCode::CREATED, Json(json!({ "id": format!("video{id}"), "status": status })))
        .into_response()
}

async fn youtube_bytes(
    State(fake): State<Fake>,
    Path(id): Path<usize>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !is_in(&headers, "Bearer") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some((there, size, is_out)) = fake.how_far(id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let privacy = fake.inner().uploads.get(id).map_or(String::new(), |u| u.privacy.clone());
    let mode = fake.mode("youtube").await;
    let resume = |there: usize| {
        let mut answer = StatusCode::PERMANENT_REDIRECT.into_response();
        if there > 0
            && let Ok(range) = format!("bytes=0-{}", there - 1).parse()
        {
            answer.headers_mut().insert(header::RANGE, range);
        }
        answer
    };
    if text_of(&headers, "content-range") == format!("bytes */{size}") {
        return match mode {
            Mode::Lost => StatusCode::SERVICE_UNAVAILABLE.into_response(),
            Mode::WholeAndLost => resume(there),
            Mode::SlowLook => {
                tokio::time::sleep(Duration::from_secs(12)).await;
                resume(there)
            }
            _ if is_out => youtube_video(id, &privacy),
            _ => resume(there),
        };
    }
    if range(&headers) != Some((there, size - 1, size)) || body.len() != size - there {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if mode == Mode::Half && there == 0 {
        fake.take(id, &body[..size / 2]);
        return hang_up();
    }
    fake.take(id, &body);
    fake.put_out("youtube", id);
    match mode {
        Mode::Lost | Mode::LostButTold => hang_up(),
        Mode::Whole | Mode::WholeAndLost => resume(size),
        Mode::Partly => youtube_video(id, "private"),
        _ => youtube_video(id, &privacy),
    }
}

fn youtube_error(status: StatusCode, reason: &str) -> Response {
    let code = status.as_u16();
    refusal(status, json!({ "error": { "code": code, "errors": [{ "reason": reason }] } }))
}

type Asked = Query<BTreeMap<String, String>>;

/// The behaviour of what reads, or the refusal of a question that is not as described.
async fn reads(fake: &Fake, headers: &HeaderMap) -> Result<Mode, Response> {
    if text_of(headers, "authorization") != format!("Bearer {READ_TOKEN}") {
        return Err(youtube_error(StatusCode::UNAUTHORIZED, "authError"));
    }
    match fake.mode("youtube-read").await {
        Mode::Quota => Err(youtube_error(StatusCode::FORBIDDEN, "quotaExceeded")),
        Mode::NotEnabled => Err(youtube_error(StatusCode::FORBIDDEN, "accessNotConfigured")),
        Mode::Lost => Err(hang_up()),
        Mode::Refuse => {
            Err((StatusCode::INTERNAL_SERVER_ERROR, text_of(headers, "authorization").to_owned())
                .into_response())
        }
        mode => Ok(mode),
    }
}

async fn youtube_channel(
    State(fake): State<Fake>,
    Query(query): Asked,
    headers: HeaderMap,
) -> Response {
    let is_for_comments = text_of(&headers, "authorization").ends_with(COMMENT_TOKEN);
    let mode = if is_for_comments {
        fake.mode("youtube-comments").await
    } else {
        match reads(&fake, &headers).await {
            Ok(mode) => mode,
            Err(refusal) => return refusal,
        }
    };
    let is = |key: &str, value: &str| query.get(key).is_some_and(|given| given == value);
    if !is("mine", "true") || !is("part", "snippet") {
        return youtube_error(StatusCode::BAD_REQUEST, "missingRequiredParameter");
    }
    let ours = json!({ "id": "channel-ours", "snippet": { "title": "Skúšobný kanál" } });
    let items = if mode == Mode::NoChannel { json!([]) } else { json!([ours]) };
    Json(json!({ "kind": "youtube#channelListResponse", "items": items })).into_response()
}

fn is_out(fake: &Fake, video: &str) -> bool {
    let id = video.strip_prefix("video").and_then(|id| id.parse().ok());
    id.and_then(|id| fake.how_far(id)).is_some_and(|(_, _, is_out)| is_out)
}

fn today() -> Date {
    Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::UTC).date()
}

fn days_ago(days: i32) -> Date {
    today().saturating_sub(jiff::Span::new().days(days))
}

/// So many days ago every video here went out.
const AGE: i32 = 40;

/// 1204 views, 87 likes and 2 comments, whichever video it is.
async fn youtube_now(
    State(fake): State<Fake>,
    Query(query): Asked,
    headers: HeaderMap,
) -> Response {
    let mode = match reads(&fake, &headers).await {
        Ok(mode) => mode,
        Err(refusal) => return refusal,
    };
    let ids: Vec<&str> = query.get("id").map(|ids| ids.split(',').collect()).unwrap_or_default();
    if query.get("part").is_none_or(|part| part != "snippet,statistics,status") || ids.len() > 50 {
        return youtube_error(StatusCode::BAD_REQUEST, "invalidParameter");
    }
    let (channel, name) = if mode == Mode::OtherChannel {
        ("channel-other", "Iný kanál")
    } else {
        ("channel-ours", "Skúšobný kanál")
    };
    let one = |id: &&str| {
        let mut counts = json!({ "viewCount": "1204", "likeCount": "87", "commentCount": "2" });
        if mode == Mode::Off {
            counts = json!({ "viewCount": "1204" });
        }
        let privacy = if mode == Mode::Private { "private" } else { "public" };
        json!({ "id": id, "statistics": counts, "status": { "privacyStatus": privacy },
            "snippet": { "channelId": channel, "channelTitle": name,
                "publishedAt": format!("{}T12:00:00Z", days_ago(if mode == Mode::Young { 5 } else { AGE })) } })
    };
    let shown = ids.iter().filter(|id| mode != Mode::Missing && is_out(&fake, id));
    Json(json!({ "items": shown.map(one).collect::<Vec<_>>() })).into_response()
}

/// From the day of the video until three days ago, as late as YouTube is. Six days ago is left out.
/// Every day has 20 views, 2 likes, 1 share and 5 minutes, and no comment.
async fn youtube_days(
    State(fake): State<Fake>,
    Query(query): Asked,
    headers: HeaderMap,
) -> Response {
    let mode = match reads(&fake, &headers).await {
        Ok(mode) => mode,
        Err(refusal) => return refusal,
    };
    let get = |key: &str| query.get(key).map(String::as_str).unwrap_or_default();
    let day = |key: &str| get(key).parse::<Date>().ok();
    let video = get("filters").strip_prefix("video==").unwrap_or_default();
    let columns = ["day", "views", "likes", "comments", "shares", "estimatedMinutesWatched"];
    let is_right = get("ids") == "channel==MINE"
        && get("dimensions") == "day"
        && get("metrics") == columns[1..].join(",")
        && is_out(&fake, video);
    let (Some(from), Some(to), true) = (day("startDate"), day("endDate"), is_right) else {
        return youtube_error(StatusCode::BAD_REQUEST, "badRequest");
    };
    if mode == Mode::NoDays {
        return youtube_error(StatusCode::INTERNAL_SERVER_ERROR, "backendError");
    }
    let heads: Vec<Value> = columns.iter().map(|name| json!({ "name": name })).collect();
    if mode == Mode::Empty {
        return Json(json!({ "columnHeaders": heads })).into_response();
    }
    let days = (3..=AGE).rev().filter(|ago| *ago != 6).map(days_ago);
    let days = days.filter(|day| (from..=to).contains(day));
    let rows: Vec<Value> = days.map(|day| json!([day, 20, 2, 0, 1, 5])).collect();
    Json(json!({ "columnHeaders": heads, "rows": rows })).into_response()
}

/// An answer of ours that is out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// The comment that it answers.
    pub parent: String,
    pub text: String,
}

/// The behaviour of what works with comments, or the refusal of a question that is not allowed.
async fn comments(fake: &Fake, headers: &HeaderMap) -> Result<Mode, Response> {
    if text_of(headers, "authorization") != format!("Bearer {COMMENT_TOKEN}") {
        return Err(youtube_error(StatusCode::UNAUTHORIZED, "authError"));
    }
    match fake.mode("youtube-comments").await {
        Mode::Quota => Err(youtube_error(StatusCode::FORBIDDEN, "quotaExceeded")),
        Mode::Off => Err(youtube_error(StatusCode::FORBIDDEN, "commentsDisabled")),
        Mode::Lost => Err(hang_up()),
        mode => Ok(mode),
    }
}

fn comment(id: &str, channel: &str, who: &str, text: &str, likes: usize) -> Value {
    json!({ "id": id, "snippet": { "authorDisplayName": who, "textDisplay": text,
        "authorChannelId": { "value": channel }, "likeCount": likes,
        "publishedAt": format!("{}T17:05:{likes:02}Z", days_ago(2)) } })
}

/// The answers to a comment. The second comment has three from the beginning.
fn replies(fake: &Fake, parent: &str) -> Vec<Value> {
    let old = if parent.starts_with("Ug-two-") { 3 } else { 0 };
    let old = (0..old).map(|n| {
        comment(
            &format!("{parent}.old{n}"),
            "channel-tri",
            "@divak-tri",
            &format!("Je na kanáli {n}."),
            n,
        )
    });
    let ours = fake.replies().into_iter().enumerate().filter(|(_, reply)| reply.parent == parent);
    let ours = ours.map(|(n, reply)| {
        let mut one = comment(
            &format!("{parent}.ours{n}"),
            "channel-ours",
            "@skusobny-kanal",
            &reply.text,
            0,
        );
        one["snippet"]["publishedAt"] = json!(Timestamp::now().to_string());
        one
    });
    old.chain(ours).collect()
}

/// A comment with two lines, and one with markup in it. Nobody has written them.
fn thread(fake: &Fake, mode: Mode, id: &str) -> Option<Value> {
    let (kind, video) = id.rsplit_once('-')?;
    let first = match kind {
        "Ug-one" => comment(id, "channel-jeden", "@divak-jeden", "Toto mi pomohlo.\nĎakujem!", 3),
        "Ug-two" => {
            let text = "<b>Kde</b> nájdem <img src=x> celé video?";
            comment(id, "channel-dva", "@divak-dva", text, 0)
        }
        _ => return None,
    };
    if !is_out(fake, video) {
        return None;
    }
    let mut all = replies(fake, id);
    let count = all.len();
    all.truncate(1);
    let channel = if mode == Mode::OtherChannel { "channel-other" } else { "channel-ours" };
    Some(json!({ "id": id,
        "snippet": { "channelId": channel, "videoId": video, "topLevelComment": first,
            "canReply": mode != Mode::Partly, "totalReplyCount": count },
        "replies": { "comments": all } }))
}

async fn youtube_threads(
    State(fake): State<Fake>,
    Query(query): Asked,
    headers: HeaderMap,
) -> Response {
    let mode = match comments(&fake, &headers).await {
        Ok(mode) => mode,
        Err(refusal) => return refusal,
    };
    let get = |key: &str| query.get(key).map(String::as_str).unwrap_or_default();
    if let Some(id) = query.get("id") {
        let one: Vec<Value> = thread(&fake, mode, id).into_iter().collect();
        return Json(json!({ "items": one })).into_response();
    }
    if get("part") != "snippet,replies" || get("textFormat") != "plainText" {
        return youtube_error(StatusCode::BAD_REQUEST, "invalidParameter");
    }
    let video = get("videoId");
    if !is_out(&fake, video) || mode == Mode::Missing {
        return youtube_error(StatusCode::NOT_FOUND, "videoNotFound");
    }
    let all = if mode == Mode::Empty { Vec::new() } else { vec!["Ug-one", "Ug-two"] };
    let all = all.iter().filter_map(|kind| thread(&fake, mode, &format!("{kind}-{video}")));
    Json(json!({ "items": all.collect::<Vec<_>>() })).into_response()
}

/// Two on a page.
async fn youtube_replies(
    State(fake): State<Fake>,
    Query(query): Asked,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = comments(&fake, &headers).await {
        return refusal;
    }
    let get = |key: &str| query.get(key).map(String::as_str).unwrap_or_default();
    if get("part") != "snippet" || get("textFormat") != "plainText" || get("parentId").is_empty() {
        return youtube_error(StatusCode::BAD_REQUEST, "invalidParameter");
    }
    let from: usize = get("pageToken").parse().unwrap_or(0);
    let all = replies(&fake, get("parentId"));
    let mut told = json!({ "items": all.iter().skip(from).take(2).collect::<Vec<_>>() });
    if all.len() > from + 2 {
        told["nextPageToken"] = json!((from + 2).to_string());
    }
    Json(told).into_response()
}

async fn youtube_reply(
    State(fake): State<Fake>,
    Query(query): Asked,
    headers: HeaderMap,
    Json(about): Json<Value>,
) -> Response {
    let mode = match comments(&fake, &headers).await {
        Ok(mode) => mode,
        Err(refusal) => return refusal,
    };
    let about = &about["snippet"];
    let text = |name: &str| about[name].as_str().unwrap_or_default().to_owned();
    let (parent, text) = (text("parentId"), text("textOriginal"));
    if query.get("part").is_none_or(|part| part != "snippet") || text.is_empty() {
        return youtube_error(StatusCode::BAD_REQUEST, "commentTextRequired");
    }
    if mode == Mode::Refuse {
        let error = json!({ "code": 403, "message": text, "errors": [{ "reason": "forbidden" }] });
        return refusal(StatusCode::FORBIDDEN, json!({ "error": error }));
    }
    if mode == Mode::SlowInsert {
        tokio::time::sleep(Duration::from_secs(6)).await;
    }
    if mode == Mode::Broken {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if thread(&fake, mode, &parent).is_none() {
        return youtube_error(StatusCode::NOT_FOUND, "parentCommentNotFound");
    }
    fake.inner().replies.push(Reply { parent: parent.clone(), text });
    match mode {
        Mode::LostButTold => hang_up(),
        Mode::ErrorButOut => youtube_error(StatusCode::INTERNAL_SERVER_ERROR, "backendError"),
        _ => Json(json!({ "id": format!("{parent}.new"), "snippet": about })).into_response(),
    }
}

fn graph_error(code: i32, message: &str) -> Response {
    let error = json!({ "message": message, "type": "OAuthException", "code": code });
    refusal(StatusCode::BAD_REQUEST, json!({ "error": error }))
}

async fn instagram_begin(
    State(fake): State<Fake>,
    Path(account): Path<String>,
    headers: HeaderMap,
    Form(form): Fields,
) -> Response {
    let mode = fake.mode("instagram").await;
    if !is_in(&headers, "Bearer") || mode == Mode::LoggedOut {
        return graph_error(190, "the token is over");
    }
    let is = |key: &str, value: &str| form.get(key).is_some_and(|given| given == value);
    let address = form.get("video_url").and_then(|url| url.strip_prefix("https://files.invalid"));
    let Some(path) = address.filter(|_| account == ACCOUNT && is("media_type", "REELS")) else {
        return graph_error(100, "wrong parameter");
    };
    let text = form.get("caption").cloned().unwrap_or_default();
    // Without the file the container ends in an error, as with a video that it does not want.
    let bytes =
        if mode == Mode::Refuse { Vec::new() } else { std::fs::read(path).unwrap_or_default() };
    let id = fake.begin(Upload { text, bytes, ..Upload::default() });
    Json(json!({ "id": id.to_string(), "uri": "" })).into_response()
}

async fn instagram_publish(
    State(fake): State<Fake>,
    Path(account): Path<String>,
    headers: HeaderMap,
    Form(form): Fields,
) -> Response {
    let id = form.get("creation_id").and_then(|id| id.parse().ok());
    let Some((there, _, is_out)) = id.and_then(|id| fake.how_far(id)) else {
        return graph_error(24, "no such container");
    };
    if !is_in(&headers, "Bearer") || account != ACCOUNT || there == 0 || is_out {
        return graph_error(9007, "not ready");
    }
    let id = id.unwrap_or_default();
    let mode = fake.mode("instagram").await;
    let presses = fake.count(id, |upload| &mut upload.presses);
    if mode == Mode::NotReadyButOut {
        fake.put_out("instagram", id);
    }
    if matches!(mode, Mode::Stutter | Mode::NotReadyButOut) && presses == 1 {
        let error = json!({ "code": 9007, "error_subcode": 2_207_027, "message": "not ready" });
        return refusal(StatusCode::BAD_REQUEST, json!({ "error": error }));
    }
    fake.put_out("instagram", id);
    match mode {
        Mode::Lost | Mode::LostButTold => hang_up(),
        Mode::ErrorButOut | Mode::ErrorAndLost => graph_error(2, "try again later"),
        Mode::Partly => {
            Json(json!({ "id": format!("m{id}"), "config_issue": "CAPTION_NOT_ATTACHED" }))
                .into_response()
        }
        _ => Json(json!({ "id": format!("m{id}") })).into_response(),
    }
}

/// A container, a media that is out, whose number begins with `m`, or a video of Facebook, `v`.
async fn instagram_look(
    State(fake): State<Fake>,
    Path(node): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !is_in(&headers, "Bearer") {
        return graph_error(190, "no token");
    }
    if let Some(id) = node.strip_prefix('v') {
        return facebook_look(&fake, &headers, id).await;
    }
    if let Some(id) = node.strip_prefix('m') {
        return Json(json!({ "permalink": format!("https://www.instagram.com/reel/fake{id}/") }))
            .into_response();
    }
    let Some((there, _, is_out)) = node.parse().ok().and_then(|id| fake.how_far(id)) else {
        return graph_error(24, "no such container");
    };
    let mode = fake.mode("instagram").await;
    let looks = fake.count(node.parse().unwrap_or_default(), |upload| &mut upload.looks);
    if mode == Mode::Stutter && looks == 1 {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    // While it fetches the video.
    if mode == Mode::Half {
        return hang_up();
    }
    let code = match (is_out, there) {
        (true, _) if mode == Mode::Lost => "IN_PROGRESS",
        (true, _) if mode == Mode::NotReadyButOut && looks == 2 => "FINISHED",
        (true, _) if mode == Mode::ErrorAndLost => "FINISHED",
        (true, _) => "PUBLISHED",
        (false, 0) => "ERROR",
        // It is still fetching it.
        (false, _) if looks == 1 => "IN_PROGRESS",
        (false, _) => "FINISHED",
    };
    Json(json!({ "status_code": code, "status": code })).into_response()
}

/// `start` comes as JSON and `finish` as a form.
async fn facebook_begin_or_end(
    State(fake): State<Fake>,
    Path(page): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some((service, number)) = page_in(&headers, "Bearer") else {
        return graph_error(190, "no token of a page");
    };
    let mode = fake.mode(service).await;
    if mode == Mode::LoggedOut {
        return graph_error(190, "the token is over");
    }
    if page != number {
        return graph_error(100, "no such page");
    }
    if serde_json::from_slice::<Value>(&body).is_ok_and(|start| start["upload_phase"] == "start") {
        let id = fake.begin(Upload::default());
        return Json(json!({ "video_id": format!("v{id}"), "upload_url": "" })).into_response();
    }
    let request = Request::new(Body::from(body));
    let (mut parts, body) = request.into_parts();
    parts.method = Method::POST;
    parts.headers = headers;
    let form = Fields::from_request(Request::from_parts(parts, body), &()).await;
    let Ok(Form(form)) = form else { return graph_error(100, "no form") };
    let is = |key: &str, value: &str| form.get(key).is_some_and(|given| given == value);
    let id = form.get("video_id").and_then(|id| id.strip_prefix('v')?.parse().ok());
    let far = id.and_then(|id| fake.how_far(id));
    let is_ready = far.is_some_and(|(there, _, is_out)| there > 0 && !is_out);
    if !is("upload_phase", "finish") || !is("video_state", "PUBLISHED") || !is_ready {
        return graph_error(100, "wrong parameter");
    }
    let id = id.unwrap_or_default();
    if let Some(upload) = fake.inner().uploads.get_mut(id) {
        upload.text = form.get("description").cloned().unwrap_or_default();
    }
    // It takes the video and finds only later that it cannot work with it.
    if mode != Mode::Partly {
        fake.put_out(service, id);
    }
    if matches!(mode, Mode::Lost | Mode::LostButTold) {
        return hang_up();
    }
    if matches!(mode, Mode::ErrorButOut | Mode::ErrorAndLost) {
        return graph_error(1, "an unknown error");
    }
    Json(json!({ "success": true })).into_response()
}

async fn facebook_bytes(
    State(fake): State<Fake>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some((service, _)) = page_in(&headers, "OAuth") else {
        return graph_error(190, "no token of a page");
    };
    let is_right = text_of(&headers, "content-type") == "application/octet-stream"
        && text_of(&headers, "offset") == "0"
        && text_of(&headers, "file_size") == body.len().to_string();
    let mode = fake.mode(service).await;
    if mode == Mode::Half {
        return hang_up();
    }
    let id = id.strip_prefix('v').and_then(|id| id.parse().ok());
    let Some(id) = id.filter(|_| is_right && mode != Mode::Refuse) else {
        let why = json!({ "retriable": false, "type": "ProcessingFailedError",
            "message": text_of(&headers, "authorization") });
        return refusal(StatusCode::BAD_REQUEST, json!({ "debug_info": why }));
    };
    fake.take(id, &body);
    Json(json!({ "success": true })).into_response()
}

async fn facebook_look(fake: &Fake, headers: &HeaderMap, id: &str) -> Response {
    let Some((service, _)) = page_in(headers, "Bearer") else {
        return graph_error(190, "no token of a page");
    };
    let Some((_, _, is_out)) = id.parse().ok().and_then(|id| fake.how_far(id)) else {
        return graph_error(100, "no such video");
    };
    let status = match fake.mode(service).await {
        Mode::Partly => json!({ "video_status": "error", "processing_phase":
            { "status": "error", "error": { "message": "Resolution too low." } } }),
        mode if is_out && !matches!(mode, Mode::Lost | Mode::ErrorAndLost) => {
            json!({ "video_status": "ready", "publishing_phase":
            { "status": "completed", "publish_status": "published" } })
        }
        _ => {
            json!({ "video_status": "processing", "publishing_phase": { "status": "not_started" } })
        }
    };
    Json(json!({ "status": status })).into_response()
}

const GRANTED_BY_TIKTOK: [&str; 4] =
    ["user.info.basic", "video.list", "video.publish", "video.upload"];

fn zernio_error(status: StatusCode, code: &str) -> Response {
    refusal(status, json!({ "error": { "code": code, "message": "", "requestId": "1" } }))
}

/// The key to Zernio is the usual token.
fn has_key(headers: &HeaderMap) -> bool {
    token_in(headers, "Bearer") == Some(TOKEN)
}

async fn zernio_account(
    State(fake): State<Fake>,
    Path(account): Path<String>,
    Query(query): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let mode = fake.mode("tiktok").await;
    if !has_key(&headers) {
        return zernio_error(StatusCode::UNAUTHORIZED, "invalid_credentials");
    }
    let mut permissions = GRANTED_BY_TIKTOK.to_vec();
    if mode.is_too_much() {
        permissions.push("video.delete");
    }
    if mode == Mode::NoScopes || query.get("include").is_none_or(|with| with != "permissions") {
        permissions.clear();
    }
    if account != ACCOUNT {
        return zernio_error(StatusCode::NOT_FOUND, "not_found");
    }
    Json(json!({ "id": account, "platform": "tiktok", "status": "connected",
        "needsReconnection": mode == Mode::LoggedOut, "permissions": permissions }))
    .into_response()
}

/// The videos on the account, as TikTok gives them: with more behind the address.
async fn zernio_videos(
    State(fake): State<Fake>,
    Path(account): Path<String>,
    headers: HeaderMap,
) -> Response {
    let mode = fake.mode("tiktok").await;
    if !has_key(&headers) || account != ACCOUNT {
        return zernio_error(StatusCode::UNAUTHORIZED, "invalid_credentials");
    }
    if mode == Mode::Broken {
        return zernio_error(StatusCode::BAD_GATEWAY, "provider_unavailable");
    }
    let one = |id: &str, text: &str| {
        json!({ "id": id, "message": text, "createdTime": "2026-12-29T08:12:27.000Z",
            "picture": "https://pictures.invalid/1.png", "platform": "tiktok",
            "permalink": format!("https://www.tiktok.com/@ucet/video/{id}?utm_source=1") })
    };
    let mut all = Vec::new();
    if mode == Mode::ManyByHand {
        all.extend((0..11).map(|number| one(&format!("older-{number}"), "Staršie")));
        all[0]["permalink"] = Value::Null;
    }
    if matches!(mode, Mode::ByHand | Mode::ManyByHand) {
        all.push(one("by-hand", "Aká je tvoja rýchlosť?"));
        let inner = fake.inner();
        let ours = inner.uploads.iter().enumerate().filter(|(_, upload)| upload.on == "tiktok");
        all.extend(ours.map(|(id, upload)| one(&id.to_string(), &upload.text)));
    }
    Json(json!({ "data": all, "pagination": { "nextCursor": null, "hasMore": false } }))
        .into_response()
}

fn zernio_post(id: usize, status: &str, one: &Value) -> Value {
    json!({ "id": format!("p{id}"), "status": status, "platforms": [one] })
}

/// Only a draft: what would publish at once is refused, because our client never asks for it.
async fn zernio_begin(
    State(fake): State<Fake>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let mode = fake.mode("tiktok").await;
    if !has_key(&headers) {
        return zernio_error(StatusCode::UNAUTHORIZED, "invalid_credentials");
    }
    if mode == Mode::Half {
        return hang_up();
    }
    let to = &body["platforms"][0];
    let options = &to["platformOptions"];
    let path = body["mediaItems"][0]["url"].as_str();
    let path = path.and_then(|url| url.strip_prefix("https://files.invalid"));
    let is_right = body["isDraft"] == true
        && body["publishNow"].is_null()
        && !text_of(&headers, "idempotency-key").is_empty()
        && to["platform"] == "tiktok"
        && to["accountId"] == ACCOUNT
        && options["privacyLevel"] == "PUBLIC_TO_EVERYONE";
    let (Some(path), true) = (path, is_right) else {
        return zernio_error(StatusCode::BAD_REQUEST, "invalid_field_value");
    };
    let bytes = std::fs::read(path).unwrap_or_default();
    let text = body["content"].as_str().unwrap_or_default().to_owned();
    // What TikTok would tell everybody, where a test can see it.
    let title = if options["videoMadeWithAi"] == true { "AI" } else { "" }.to_owned();
    let id = fake.begin(Upload { title, text, bytes, ..Upload::default() });
    let one = json!({ "platform": "tiktok", "status": "pending" });
    (StatusCode::CREATED, Json(zernio_post(id, "draft", &one))).into_response()
}

fn number_of(post: &str) -> Option<usize> {
    post.strip_prefix('p')?.parse().ok()
}

async fn zernio_publish(
    State(fake): State<Fake>,
    Path(post): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let mode = fake.mode("tiktok").await;
    let id = number_of(&post).filter(|id| fake.how_far(*id).is_some_and(|(.., is_out)| !is_out));
    let Some(id) = id.filter(|_| has_key(&headers)) else {
        return zernio_error(StatusCode::NOT_FOUND, "not_found");
    };
    if mode == Mode::Refuse {
        let given = text_of(&headers, "authorization");
        let error = json!({ "code": "duplicate_content", "message": given });
        return refusal(StatusCode::CONFLICT, json!({ "error": error }));
    }
    if body != json!({ "isDraft": false, "publishNow": true }) {
        return zernio_error(StatusCode::BAD_REQUEST, "unknown_field");
    }
    fake.count(id, |upload| &mut upload.presses);
    if mode != Mode::Partly {
        fake.put_out("tiktok", id);
    }
    match mode {
        Mode::Lost | Mode::LostButTold => hang_up(),
        Mode::ErrorButOut | Mode::ErrorAndLost => {
            zernio_error(StatusCode::BAD_GATEWAY, "platform_api_error")
        }
        _ => {
            let one = json!({ "platform": "tiktok", "status": "pending" });
            (StatusCode::ACCEPTED, Json(zernio_post(id, "scheduled", &one))).into_response()
        }
    }
}

async fn zernio_look(
    State(fake): State<Fake>,
    Path(post): Path<String>,
    headers: HeaderMap,
) -> Response {
    let id = number_of(&post).filter(|_| has_key(&headers));
    let Some((id, (.., is_out))) = id.and_then(|id| Some((id, fake.how_far(id)?))) else {
        return zernio_error(StatusCode::NOT_FOUND, "not_found");
    };
    let looks = fake.count(id, |upload| &mut upload.looks);
    let is_pressed = fake.inner().uploads[id].presses > 0;
    let mode = fake.mode("tiktok").await;
    if mode == Mode::Lost || mode == Mode::Stutter && looks == 1 {
        return zernio_error(StatusCode::BAD_GATEWAY, "provider_unavailable");
    }
    let (status, one) = match mode {
        _ if !is_pressed => ("draft", json!({ "status": "pending" })),
        Mode::Partly => {
            let error = json!({ "message": "frame_rate_check_failed", "category": "user_content",
                "source": "user" });
            ("failed", json!({ "status": "failed", "error": error }))
        }
        Mode::ErrorAndLost => ("publishing", json!({ "status": "uploading" })),
        // The address comes later than the video.
        mode if is_out && (looks == 1 || mode == Mode::NoAddress) => {
            ("published", json!({ "status": "published", "platformPostUrl": null }))
        }
        _ => {
            // Not always written the same way as in the list.
            let more = if mode == Mode::ByHand { "?utm_source=2" } else { "" };
            let link = format!("https://www.tiktok.com/@ucet/video/{id}{more}");
            ("published", json!({ "status": "published", "platformPostUrl": link }))
        }
    };
    Json(zernio_post(id, status, &one)).into_response()
}
