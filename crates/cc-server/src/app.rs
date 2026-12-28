use std::collections::BTreeMap;
use std::path::Path as FilePath;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use cc_core::{Service, Text, api, problems};
use cc_publish::{Failure, Services, Why};
use tokio::sync::broadcast;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

use crate::clips::Found;
use crate::store::Of;
use crate::{Clips, Door, Store};

/// Something is said on a quiet connection, or Cloudflare ends it after 100 seconds.
const QUIET: Duration = Duration::from_secs(30);

struct Inner {
    door: Door,
    clips: Clips,
    store: Store,
    services: Services,
    addresses: BTreeMap<Service, String>,
    /// The slug of a clip that has changed.
    changed: broadcast::Sender<String>,
}

#[derive(Clone)]
pub struct App(Arc<Inner>);

/// Who asks. The guard puts it there.
#[derive(Clone)]
struct Who(String);

struct Refused(api::Error);

impl From<api::Error> for Refused {
    fn from(error: api::Error) -> Self {
        Self(error)
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        let status = match self.0 {
            api::Error::Login => StatusCode::FORBIDDEN,
            api::Error::NotFound => StatusCode::NOT_FOUND,
            api::Error::State(_) | api::Error::Changed | api::Error::NotConnected => {
                StatusCode::CONFLICT
            }
            api::Error::Text(_) => StatusCode::UNPROCESSABLE_ENTITY,
            api::Error::Server => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(self.0)).into_response()
    }
}

type Answer<T> = Result<Json<T>, Refused>;

impl App {
    /// # Errors
    /// When the database is broken.
    pub fn new(
        door: Door,
        clips: Clips,
        store: Store,
        services: Services,
        addresses: BTreeMap<Service, String>,
    ) -> Result<Self, String> {
        store.recover().map_err(|error| format!("{error:?}"))?;
        let changed = broadcast::Sender::new(64);
        Ok(Self(Arc::new(Inner { door, clips, store, services, addresses, changed })))
    }

    /// `page` is the folder with the page that Trunk has built.
    pub fn router(self, page: &FilePath) -> Router {
        // The names of the files have a hash, all but `index.html`, so it is asked for each time.
        let fresh = HeaderValue::from_static("private, no-cache");
        Router::new()
            .route("/api/clips", get(clips))
            .route("/api/clips/{slug}", get(clip))
            .route("/api/clips/{slug}/video", get(video))
            .route("/api/clips/{slug}/{service}", put(save))
            .route("/api/clips/{slug}/{service}/publish", post(press))
            .route("/api/clips/{slug}/{service}/looked", post(looked))
            .route("/api/changes", get(changes))
            .fallback_service(ServeDir::new(page))
            .layer(from_fn_with_state(self.clone(), guard))
            // Below the guard's layer: this one is for everybody, and says nothing but the version.
            .route("/api/status", get(status))
            .layer(SetResponseHeaderLayer::if_not_present(header::CACHE_CONTROL, fresh))
            .with_state(self)
    }

    fn shown(&self, found: &Found) -> Result<api::Clip, api::Error> {
        let slug = found.slug.clone();
        let Some(file) = &found.file else {
            return Ok(api::Clip { title: slug.clone(), slug, is_broken: true, posts: Vec::new() });
        };
        let post = |service: Service| {
            let proposal = file.texts.get(&service).cloned().unwrap_or_default();
            let row = self.0.store.post(Of { clip: &slug, service, proposal: &proposal })?;
            Ok(api::Post {
                service,
                is_connected: self.0.services.is_connected(service),
                account: self.0.addresses.get(&service).cloned(),
                state: row.state,
                text: row.text,
                link: row.link,
                note: row.note,
                answer: row.answer,
            })
        };
        let posts = Service::ALL.into_iter().map(post).collect::<Result<_, api::Error>>()?;
        Ok(api::Clip { title: file.title.clone(), slug, is_broken: false, posts })
    }

    /// The clip and the proposal for one service.
    fn find(&self, slug: &str, service: &str) -> Result<(Found, Service, Text), api::Error> {
        let service = Service::from_key(service).ok_or(api::Error::NotFound)?;
        let found = self.0.clips.find(slug).ok_or(api::Error::NotFound)?;
        let file = found.file.as_ref().ok_or(api::Error::NotFound)?;
        let proposal = file.texts.get(&service).cloned().unwrap_or_default();
        Ok((found, service, proposal))
    }

    fn tell(&self, slug: &str) {
        // Nobody may be there to hear it.
        let _ = self.0.changed.send(slug.into());
    }

    /// Ends with the result in the database, whatever happens on the way.
    async fn publish(self, found: Found, service: Service, text: Text) {
        let (app, video) = (self.clone(), found.video);
        let sent = async move { app.0.services.publish(service, &video, &text).await };
        // In a task of its own, so that a panic comes back as an error.
        let result = tokio::spawn(sent).await.unwrap_or_else(|error| {
            Err(Failure { is_certain: false, why: Why::Unreachable, answer: error.to_string() })
        });
        let of = Of { clip: &found.slug, service, proposal: &Text::default() };
        if self.0.store.finish(of, result).is_err() {
            tracing::error!(
                clip = found.slug,
                "the result is not kept, the next start calls it unknown"
            );
        }
        self.tell(&found.slug);
    }
}

async fn guard(State(app): State<App>, mut request: Request, next: Next) -> Response {
    let Some(name) = app.0.door.who(request.headers()).await else {
        return Refused(api::Error::Login).into_response();
    };
    request.extensions_mut().insert(Who(name));
    next.run(request).await
}

async fn status() -> Json<api::Status> {
    Json(api::Status { version: env!("CARGO_PKG_VERSION").into() })
}

async fn clips(State(app): State<App>, Extension(Who(who)): Extension<Who>) -> Answer<api::Clips> {
    let all = app.0.clips.all().map_err(|error| {
        tracing::error!(%error, "the folder with the clips cannot be read");
        api::Error::Server
    })?;
    let clips = all.iter().map(|found| app.shown(found)).collect::<Result<_, _>>()?;
    Ok(Json(api::Clips { who, clips }))
}

async fn clip(State(app): State<App>, Path(slug): Path<String>) -> Answer<api::Clip> {
    let found = app.0.clips.find(&slug).ok_or(api::Error::NotFound)?;
    Ok(Json(app.shown(&found)?))
}

/// `ServeFile` answers a request for a range, without which no iPhone plays a video.
async fn video(State(app): State<App>, Path(slug): Path<String>, request: Request) -> Response {
    let Some(found) = app.0.clips.find(&slug) else {
        return Refused(api::Error::NotFound).into_response();
    };
    match ServeFile::new(found.video).try_call(request).await {
        Ok(answer) => answer.into_response(),
        Err(error) => {
            tracing::error!(slug, %error, "the video cannot be read");
            Refused(api::Error::Server).into_response()
        }
    }
}

async fn save(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path((slug, service)): Path<(String, String)>,
    Json(api::Save { seen, mut text }): Json<api::Save>,
) -> Answer<api::Clip> {
    let (found, service, proposal) = app.find(&slug, &service)?;
    if !service.has_title() {
        text.title.clone_from(&seen.title);
    }
    app.0.store.save(Of { clip: &slug, service, proposal: &proposal }, &who, &seen, text)?;
    app.tell(&slug);
    Ok(Json(app.shown(&found)?))
}

async fn press(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path((slug, service)): Path<(String, String)>,
    Json(api::Press { seen }): Json<api::Press>,
) -> Answer<api::Clip> {
    let (found, service, proposal) = app.find(&slug, &service)?;
    if !app.0.services.is_connected(service) {
        return Err(api::Error::NotConnected.into());
    }
    if let Some(problem) = problems(service, &seen).first() {
        return Err(api::Error::Text(problem.words()).into());
    }
    let row = app.0.store.press(Of { clip: &slug, service, proposal: &proposal }, &who, &seen)?;
    let shown = app.shown(&found);
    // From here on it goes out, also when the person closes the page.
    tokio::spawn(app.clone().publish(found, service, row.text));
    app.tell(&slug);
    Ok(Json(shown?))
}

async fn looked(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path((slug, service)): Path<(String, String)>,
    Json(api::Looked { is_there }): Json<api::Looked>,
) -> Answer<api::Clip> {
    let (found, service, proposal) = app.find(&slug, &service)?;
    app.0.store.looked(Of { clip: &slug, service, proposal: &proposal }, &who, is_there)?;
    app.tell(&slug);
    Ok(Json(app.shown(&found)?))
}

/// A WebSocket that says which clip has changed. The page then asks for it.
async fn changes(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    let changed = app.0.changed.subscribe();
    upgrade.on_upgrade(move |socket| tell(socket, changed))
}

async fn tell(mut socket: WebSocket, mut changed: broadcast::Receiver<String>) {
    loop {
        let message = tokio::select! {
            slug = changed.recv() => match slug {
                Ok(slug) => Message::text(slug),
                // It has missed some, so it starts anew.
                Err(_) => return,
            },
            said = socket.recv() => match said {
                Some(Ok(_)) => continue,
                _ => return,
            },
            () = tokio::time::sleep(QUIET) => Message::Ping(Default::default()),
        };
        if socket.send(message).await.is_err() {
            return;
        }
    }
}
