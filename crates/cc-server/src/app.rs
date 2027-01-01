mod asking;
mod news;
mod plans;
mod statistics;
mod talk;
mod uploads;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path as FilePath;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::rejection::QueryRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use cc_core::api::{Connection, Purpose, Returned};
use cc_core::plan::PlanState;
use cc_core::{
    NoteState, Refusal, Service, State as PostState, Text, answer_problem, api, problems,
    sent_problem,
};
use cc_publish::{Done, Failure, NotConnected, Note, Said, Services, Video, Videos, Why};
use jiff::tz::TimeZone;
use serde::Deserialize;
use tokio::sync::{Notify, broadcast};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;
use wstack_push::Push;

use crate::asks::{Asking, Asks, Stage};
use crate::clips::Found;
use crate::connect::{Back, Tries};
use crate::store::{Attempt, Looked, Of};
use crate::uploads::PART;
use crate::{Audit, Clips, Clock, Door, Store, Uploads};
pub use news::Pace;
use statistics::Board;

/// So many videos of an account a person looks through.
const OTHERS: usize = 10;

const NOT_ASKED: &str =
    "Nič sa nezverejnilo. Načítajte stránku znova: opýta sa vás, či klip na TikToku už nie je.";

const STILL_WORKING: &str = "Služba video ešte spracúva, preto sa nedá potvrdiť, že tam nie je: \
    mohlo by vyjsť dvakrát. Stránka sa jej pýta sama a výsledok tu uvidíte.";

/// Something is said on a quiet connection, or Cloudflare ends it after 100 seconds.
const QUIET: Duration = Duration::from_secs(30);
/// So long a person waits for a service to say whether the video is there. The question goes on.
const ANSWER: Duration = Duration::from_secs(10);
/// The longest pause before a result is written once more, and before a service is asked once more.
const AGAIN: Duration = Duration::from_secs(30);
/// So often it is tried to ask a service that is busy with another clip.
const BUSY: Duration = Duration::from_secs(1);
/// So long a question for a new note is held before it has to be asked again.
const HOLD: Duration = Duration::from_secs(25);

/// Where Google sends the person back to. This address is also written at Google.
const BACK: &str = "/api/connect/youtube/back";

struct Inner {
    door: Door,
    clips: Clips,
    store: Store,
    services: Services,
    videos: Videos,
    addresses: BTreeMap<Service, String>,
    /// The public address of the page. Without it no account is connected here.
    address: Option<String>,
    tries: Tries,
    look_after: Duration,
    asks: Asks,
    board: Board,
    clock: Clock,
    /// Without it nobody brings a video.
    uploads: Option<Uploads>,
    /// Without it nobody gets notifications.
    push: Option<Push>,
    /// The only service of phones that is written to, in tests.
    only_phones_at: Option<String>,
    /// What was sent and could not be taken away from the database.
    sent: Mutex<BTreeSet<i64>>,
    /// The videos that the service still works on, as it has said last.
    held: Mutex<HashSet<Attempt>>,
    /// Where people look at the clock on the wall.
    zone: TimeZone,
    /// Wakes the one that waits for the next plan.
    replanned: Notify,
    /// The slug of a clip that has changed.
    changed: broadcast::Sender<String>,
}

/// Where a result comes from.
#[derive(Clone, Copy)]
enum Late {
    Press,
    Look,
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
            api::Error::State(_)
            | api::Error::Note(_)
            | api::Error::Changed
            | api::Error::VideoChanged
            | api::Error::Busy
            | api::Error::Silent
            | api::Error::AlreadyConnected
            | api::Error::NotConnected => StatusCode::CONFLICT,
            api::Error::Text(_) => StatusCode::UNPROCESSABLE_ENTITY,
            api::Error::Server => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(self.0)).into_response()
    }
}

type Answer<T> = Result<Json<T>, Refused>;

impl App {
    /// # Errors
    /// Without our time zone: with another one a plan would go out at a wrong hour.
    pub fn new(
        door: Door,
        clips: Clips,
        store: Store,
        services: Services,
        addresses: BTreeMap<Service, String>,
        address: Option<String>,
        look_after: Duration,
    ) -> Result<Self, String> {
        let inner = Inner {
            door,
            clips,
            store,
            services,
            videos: Videos::default(),
            addresses,
            address,
            tries: Tries::default(),
            look_after,
            asks: Asks::default(),
            board: Board::default(),
            clock: Clock::default(),
            uploads: None,
            push: None,
            only_phones_at: None,
            sent: Mutex::default(),
            held: Mutex::default(),
            zone: zone("Europe/Bratislava")?,
            replanned: Notify::new(),
            changed: broadcast::Sender::new(64),
        };
        Ok(Self(Arc::new(inner)))
    }

    /// Lets people bring videos.
    ///
    /// # Panics
    /// When the app is in use already.
    #[must_use]
    pub fn with_uploads(mut self, uploads: Uploads) -> Self {
        Arc::get_mut(&mut self.0).expect("only a new app gets a place for uploads").uploads =
            Some(uploads);
        self
    }

    /// Lets people turn notifications on. With `only` no other service of phones is written to, so
    /// that a test on a copy of the real data reaches nobody.
    ///
    /// # Panics
    /// When the app is in use already.
    #[must_use]
    pub fn with_push(mut self, push: Push, only: Option<String>) -> Self {
        let inner = Arc::get_mut(&mut self.0).expect("only a new app gets notifications");
        (inner.push, inner.only_phones_at) = (Some(push), only);
        self
    }

    /// The clock by which plans go out.
    ///
    /// # Panics
    /// When the app is in use already.
    #[must_use]
    pub fn with_clock(mut self, clock: Clock) -> Self {
        Arc::get_mut(&mut self.0).expect("only a new app gets a clock").clock = clock;
        self
    }

    /// At the start: looks at what the logins may do, and asks for the videos that were on their
    /// way when the last server ended.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn begin(&self) -> Result<(), String> {
        let open = self.0.store.recover().map_err(|error| format!("{error:?}"))?;
        self.0.store.recover_replies().map_err(|error| format!("{error:?}"))?;
        let app = self.clone();
        tokio::spawn(async move {
            for service in Service::ALL {
                if app.0.services.connection(service) == Connection::Ready
                    && let Err(failure) = app.0.services.check(service).await
                {
                    tracing::error!(
                        service = service.key(),
                        ?failure,
                        "the account is not to be used"
                    );
                }
            }
            for attempt in open {
                // It may have been decided while the ones before it were asked for.
                let Some(place) = app.place(&attempt) else { continue };
                let result = app.0.services.look(attempt.service, &place).await;
                if result.as_ref().err().is_none_or(Failure::is_certain) {
                    app.record(&attempt, Late::Look, result).await;
                }
            }
        });
        Ok(())
    }

    /// Where to ask for an attempt, as long as its result is not known.
    fn place(&self, attempt: &Attempt) -> Option<String> {
        let row = self.0.store.attempt(attempt).ok()?;
        row.place.filter(|_| row.state == PostState::Unknown)
    }

    /// Writes a result down, and tries it for as long as the server lives. Until then nobody may
    /// take it for one that is not known. After that the next start asks the service. Says whether it
    /// is written: not when somebody has decided meanwhile.
    async fn record(&self, attempt: &Attempt, from: Late, result: Result<Done, Failure>) -> bool {
        let mut pause = Duration::from_millis(100);
        let is_written = loop {
            let (app, about, result) = (self.clone(), attempt.clone(), result.clone());
            // The database may keep us waiting, and that belongs to a thread that may wait.
            let written = tokio::task::spawn_blocking(move || match from {
                Late::Press => app.0.store.finish(&about, result),
                Late::Look => app.0.store.settle(&about, result),
            });
            match written.await {
                Ok(Ok(_)) => break true,
                Ok(Err(api::Error::Server)) | Err(_) => {
                    tracing::error!(?attempt, "the result is not written yet");
                }
                // It was decided meanwhile, or there is a newer attempt.
                Ok(Err(error)) => {
                    tracing::warn!(?attempt, ?error, "the result came too late");
                    break false;
                }
            }
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(AGAIN);
        };
        self.tell(&attempt.clip);
        is_written
    }

    /// How long a service may be silent before a person decides without it: a third of the time after
    /// which somebody can say at all that the video is not there, so ten minutes. One question ends
    /// after three minutes at the latest (three requests of a minute), so it has been asked at least
    /// three times by then, and forty minutes have gone by since the press.
    fn silence(&self) -> Duration {
        self.0.look_after / 3
    }

    /// Asks until the service has answered, or has been silent for too long. Nobody has to wait for
    /// it: what it says is written down, also when the page is closed.
    async fn keep_asking(self, attempt: Attempt, place: String, asking: Asking) {
        loop {
            let (before, begun) = (asking.now().since, Instant::now());
            asking.since(before.or(Some(begun)));
            match self.0.services.look_now(attempt.service, &place).await {
                None => {
                    asking.since(before);
                    tokio::time::sleep(BUSY).await;
                    asking.was_busy(begun.elapsed());
                }
                Some(Said::Sure(result)) => {
                    asking.stage(Stage::Writing);
                    let is_written = self.record(&attempt, Late::Look, result).await;
                    return asking.stage(if is_written { Stage::Settled } else { Stage::TooLate });
                }
                Some(said @ (Said::Open | Said::Working)) => {
                    self.heard(&attempt, &said);
                    let is_open = matches!(said, Said::Open);
                    asking.stage(if is_open { Stage::Open } else { Stage::Working });
                    // Whoever has waited may be gone from here, but not from the page.
                    return self.tell(&attempt.clip);
                }
                Some(Said::Silent) if asking.now().is_silent(self.silence()) => {
                    asking.stage(Stage::Silent);
                    // The page says it now.
                    return self.tell(&attempt.clip);
                }
                Some(Said::Silent) => tokio::time::sleep(self.silence().min(AGAIN)).await,
            }
        }
    }

    /// The oldest first.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn audit(&self, clip: &str, service: Service) -> Result<Vec<Audit>, api::Error> {
        self.0.store.audit(clip, service)
    }

    /// `page` is the folder with the page that Trunk has built.
    pub fn router(self, page: &FilePath) -> Router {
        let always = |name, value| {
            SetResponseHeaderLayer::if_not_present(name, HeaderValue::from_static(value))
        };
        Router::new()
            .route("/api/clips", get(clips))
            .route("/api/clips/{slug}", get(clip))
            .route("/api/clips/{slug}/video", get(video))
            .route("/api/clips/{slug}/notes", post(send_note))
            .route("/api/clips/{slug}/discard", post(discard))
            .route("/api/uploads", post(uploads::begin))
            .route(
                "/api/uploads/{id}",
                get(uploads::far).put(uploads::put).layer(DefaultBodyLimit::max(PART)),
            )
            .route("/api/clips/{slug}/statistics", get(statistics::of_clip))
            .route("/api/clips/{slug}/comments", get(talk::comments))
            .route("/api/clips/{slug}/comments/reply", post(talk::reply))
            .route("/api/clips/{slug}/comments/reply/{key}", get(talk::came))
            .route("/api/clips/{slug}/comments/looked", post(talk::looked))
            .route("/api/statistics", get(statistics::of_all))
            .route("/api/clips/{slug}/{service}", put(save))
            .route("/api/clips/{slug}/{service}/publish", post(press))
            .route("/api/clips/{slug}/{service}/plan", post(plans::make))
            .route("/api/clips/{slug}/{service}/plan/move", post(plans::shift))
            .route("/api/clips/{slug}/{service}/plan/cancel", post(plans::cancel))
            .route("/api/clips/{slug}/{service}/looked", post(looked))
            .route("/api/clips/{slug}/{service}/others", get(others))
            .route("/api/clips/{slug}/{service}/already", post(already))
            .route("/api/clips/{slug}/{service}/take-back", post(take_back))
            .route("/api/changes", get(changes))
            .route("/api/notifications", get(news::key))
            .route("/api/notifications/on", post(news::turn_on))
            .route("/api/notifications/off", post(news::turn_off))
            .route("/wstack-push.js", get(news::worker))
            .route("/api/connect/youtube", post(connect))
            .route(BACK, get(come_back))
            .fallback_service(ServeDir::new(page))
            .layer(from_fn_with_state(self.clone(), guard))
            // Below the guard's layer: this one is for everybody, and says nothing but the version.
            .route("/api/status", get(status))
            // The names of the files have a hash, all but `index.html`, so it is asked for each time.
            .layer(always(header::CACHE_CONTROL, "private, no-cache"))
            // Nobody puts the page into another one and leads a finger to its keys.
            .layer(always(header::CONTENT_SECURITY_POLICY, "frame-ancestors 'none'"))
            .layer(always(header::X_FRAME_OPTIONS, "DENY"))
            .with_state(self)
    }

    /// What `cc-server notes` asks. Only for the socket in the data folder, which nobody but this
    /// account can open: there is no guard.
    pub fn notes_router(self) -> Router {
        Router::new()
            .route("/notes", get(open_notes))
            .route("/notes/wait", get(wait_for_note))
            .route("/notes/{id}/take", post(take_note))
            .route("/notes/{id}/answer", post(answer_note))
            .with_state(self)
    }

    /// For what reads files: a new video is read whole for its fingerprint.
    async fn reading<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> Result<T, api::Error> + Send + 'static,
    ) -> Result<T, api::Error> {
        let app = self.clone();
        tokio::task::spawn_blocking(move || work(&app)).await.unwrap_or_else(|error| {
            tracing::error!(%error, "reading");
            Err(api::Error::Server)
        })
    }

    fn open(&self, found: &Found) -> Result<Video, api::Error> {
        let is_made_with_ai = found.file.as_ref().is_some_and(|file| file.made_with_ai);
        let video = self.0.videos.open(&found.video);
        video.map(|video| video.made_with_ai(is_made_with_ai)).map_err(|error| {
            tracing::error!(clip = found.slug, %error, "the video cannot be read");
            api::Error::Server
        })
    }

    fn shown(&self, found: &Found) -> Result<api::Clip, api::Error> {
        let slug = found.slug.clone();
        let fingerprint = self.open(found).ok().map(|video| video.fingerprint().to_owned());
        let Some(file) = &found.file else {
            let title = slug.clone();
            let posts = self.open_posts(&slug, Some(found))?;
            let notes = self.0.store.notes(&slug)?;
            return Ok(api::Clip {
                title,
                slug,
                fingerprint,
                is_broken: true,
                can_discard: false,
                is_gone: false,
                posts,
                notes,
            });
        };
        let post = |service: Service| {
            let proposal = file.proposal(service).cloned().unwrap_or_default();
            self.post(Of { clip: &slug, service, proposal: &proposal }, Some(found))
        };
        let posts = Service::ALL.into_iter().map(post).collect::<Result<Vec<_>, api::Error>>()?;
        let is_waiting = |post: &api::Post| {
            post.plan.as_ref().is_some_and(|plan| plan.state == PlanState::Waiting)
        };
        let is_idle = |post: &api::Post| post.state.edit().is_ok() && !is_waiting(post);
        let can_discard = file.uploaded && posts.iter().all(is_idle);
        let title = file.title.clone();
        let notes = self.0.store.notes(&slug)?;
        Ok(api::Clip {
            title,
            slug,
            fingerprint,
            is_broken: false,
            can_discard,
            is_gone: false,
            posts,
            notes,
        })
    }

    fn post(&self, of: Of, found: Option<&Found>) -> Result<api::Post, api::Error> {
        let row = self.0.store.post(of)?;
        let attempt = Attempt { clip: of.clip.into(), service: of.service, number: row.attempt };
        let plan = self.planned(of.clip, of.service, found, &row)?;
        let ask = self.0.asks.about(&attempt).filter(|_| row.state == PostState::Unknown);
        let wait = row.wait(self.0.look_after);
        let is_working = row.state == PostState::Unknown && self.is_working(&attempt, &row);
        let not_public = Note::NotPublic.words();
        let mut note = row.note.filter(|note| !self.0.services.is_mended(of.service, note));
        let mut is_hidden = false;
        if row.state == PostState::Published {
            // What was read last is newer than what the upload has said.
            let read = self.is_seen_by_all(of.service, row.link.as_deref());
            is_hidden = read.map_or(note.as_deref() == Some(not_public), |is_seen| !is_seen);
            if is_hidden {
                note.get_or_insert_with(|| not_public.into());
            } else {
                note = note.filter(|note| note != not_public);
            }
        }
        Ok(api::Post {
            service: of.service,
            connection: self.0.services.connection(of.service),
            can_connect: self.0.address.is_some() && self.0.services.can_connect(of.service),
            visibility: self.0.services.visibility(of.service),
            is_marked_as_ai: of.service == Service::Tiktok
                && found.and_then(|f| f.file.as_ref()).is_some_and(|file| file.made_with_ai),
            account: self.0.addresses.get(&of.service).cloned(),
            wait,
            attempt: row.attempt,
            does_not_know: !is_working && ask.is_some_and(|ask| ask.does_not_know()),
            is_working,
            is_silent: ask.is_some_and(|ask| ask.is_silent(self.silence())),
            state: row.state,
            text: row.text,
            link: row.link,
            is_hidden,
            by_hand: row.by_hand,
            note,
            answer: row.answer,
            plan,
        })
    }

    /// Without the texts of `clip.json` only what is still open can be decided.
    fn open_posts(&self, clip: &str, found: Option<&Found>) -> Result<Vec<api::Post>, api::Error> {
        let open = self
            .0
            .store
            .open_posts(self.0.clock.now())?
            .into_iter()
            .filter(|(open, _)| open == clip);
        let text = Text::default();
        open.map(|(_, service)| self.post(Of { clip, service, proposal: &text }, found)).collect()
    }

    /// A clip whose folder somebody has taken away.
    fn gone(&self, slug: &str) -> Result<api::Clip, api::Error> {
        let posts = self.open_posts(slug, None)?;
        let notes = self.0.store.notes(slug)?;
        let (title, slug) = (slug.into(), slug.into());
        Ok(api::Clip {
            title,
            slug,
            fingerprint: None,
            is_broken: true,
            can_discard: false,
            is_gone: true,
            posts,
            notes,
        })
    }

    /// Every clip that there is, also one without its folder that has something open.
    fn all_clips(&self) -> Result<Vec<api::Clip>, api::Error> {
        let all = self.0.clips.all().map_err(|error| {
            tracing::error!(%error, "the folder with the clips cannot be read");
            api::Error::Server
        })?;
        let mut clips: Vec<api::Clip> =
            all.iter().map(|found| self.shown(found)).collect::<Result<_, _>>()?;
        let open = self.0.store.open_posts(self.0.clock.now())?.into_iter().map(|(slug, _)| slug);
        for slug in open.chain(self.0.store.clips_with_notes()?) {
            if clips.iter().all(|clip| clip.slug != slug) {
                clips.push(self.gone(&slug)?);
            }
        }
        Ok(clips)
    }

    /// The clip as it is now, also without its folder.
    async fn answer_open(&self, slug: String) -> Answer<api::Clip> {
        let show = move |app: &Self| match app.0.clips.find(&slug) {
            Some(found) => app.shown(&found),
            None => app.gone(&slug),
        };
        Ok(Json(self.reading(show).await?))
    }

    async fn answer(&self, found: Found) -> Answer<api::Clip> {
        Ok(Json(self.reading(move |app| app.shown(&found)).await?))
    }

    /// The clip and the proposal for one service.
    fn find(&self, slug: &str, service: &str) -> Result<(Found, Service, Text), api::Error> {
        let service = Service::from_key(service).ok_or(api::Error::NotFound)?;
        let found = self.0.clips.find(slug).ok_or(api::Error::NotFound)?;
        let file = found.file.as_ref().ok_or(api::Error::NotFound)?;
        let proposal = file.proposal(service).cloned().unwrap_or_default();
        Ok((found, service, proposal))
    }

    /// Whether the account and the rules of the service let this text out.
    fn can_go_out(
        &self,
        service: Service,
        text: &Text,
        knows_others: bool,
    ) -> Result<(), api::Error> {
        if service.is_asked_for_others() && !knows_others {
            // In words, so that also a page from before the question can show them.
            return Err(api::Error::Text(NOT_ASKED.into()));
        }
        match self.0.services.connection(service) {
            Connection::Ready => {}
            Connection::Refused(words) => return Err(api::Error::Text(words)),
            Connection::None | Connection::ByHand => return Err(api::Error::NotConnected),
        }
        match problems(service, text).first() {
            Some(problem) => Err(api::Error::Text(problem.words())),
            None => Ok(()),
        }
    }

    /// The video, if it is still the one with this fingerprint, which the person has watched.
    async fn watched(&self, found: Found, fingerprint: &str) -> Result<(Video, Found), api::Error> {
        let (video, found) = self.reading(move |app| Ok((app.open(&found)?, found))).await?;
        if video.fingerprint() == fingerprint {
            Ok((video, found))
        } else {
            Err(api::Error::VideoChanged)
        }
    }

    fn tell(&self, slug: &str) {
        // Nobody may be there to hear it.
        let _ = self.0.changed.send(slug.into());
    }

    /// Ends with the result in the database, whatever happens on the way.
    async fn publish(self, attempt: Attempt, video: Video, text: Text) {
        let (app, about) = (self.clone(), attempt.clone());
        let sent = async move {
            let keep =
                |place: &str| app.0.store.keep(&about, place).map_err(|error| format!("{error:?}"));
            app.0.services.publish(about.service, &video, &text, &keep).await
        };
        // In a task of its own, so that a panic comes back as an error.
        let result = tokio::spawn(sent)
            .await
            .unwrap_or_else(|error| Err(Failure::unknown(error.to_string())));
        // Until it is written the page says that the clip is on its way.
        self.record(&attempt, Late::Press, result).await;
    }
}

fn zone(name: &str) -> Result<TimeZone, String> {
    TimeZone::get(name).map_err(|error| format!("no time zone {name}: {error}"))
}

/// A browser says from which page a request comes. A page of somebody else has no business here,
/// and for a WebSocket nothing but this stops it.
fn is_from_here(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else { return true };
    let origin = origin.to_str().ok().and_then(|origin| origin.split_once("://"));
    let host = headers.get(header::HOST).and_then(|host| host.to_str().ok());
    matches!((origin, host), (Some((_, origin)), Some(host)) if origin.eq_ignore_ascii_case(host))
}

/// Leads the browser on from an address with a code in it, which so stays neither in its history
/// nor in what it tells the next page.
fn lead_on(to: &str) -> Response {
    let quiet = [(header::REFERRER_POLICY, "no-referrer"), (header::CACHE_CONTROL, "no-store")];
    (quiet, Redirect::to(to)).into_response()
}

async fn guard(State(app): State<App>, mut request: Request, next: Next) -> Response {
    // There a person comes from Google, and the state of the try says that it is right.
    let is_back = request.method() == Method::GET && request.uri().path() == BACK;
    if !is_back && !is_from_here(request.headers()) {
        tracing::warn!("a request from the page of somebody else");
        return Refused(api::Error::Login).into_response();
    }
    let Some(name) = app.0.door.who(request.headers()).await else {
        if is_back {
            // The page refuses them too.
            return lead_on("/");
        }
        return Refused(api::Error::Login).into_response();
    };
    request.extensions_mut().insert(Who(name));
    next.run(request).await
}

async fn status() -> Json<api::Status> {
    Json(api::Status { version: env!("CARGO_PKG_VERSION").into() })
}

async fn clips(State(app): State<App>, Extension(Who(who)): Extension<Who>) -> Answer<api::Clips> {
    Ok(Json(api::Clips { who, clips: app.reading(App::all_clips).await? }))
}

async fn clip(State(app): State<App>, Path(slug): Path<String>) -> Answer<api::Clip> {
    let clip = app.answer_open(slug).await?;
    // Neither a folder nor anything to decide.
    if clip.is_gone
        && clip.posts.is_empty()
        && !app.0.store.clips_with_notes()?.contains(&clip.slug)
    {
        return Err(api::Error::NotFound.into());
    }
    Ok(clip)
}

#[derive(Deserialize)]
struct Which {
    /// The fingerprint of the video that the page knows.
    v: Option<String>,
    /// To be kept, not to be played.
    download: Option<String>,
}

/// `ServeFile` answers a request for a range, without which no iPhone plays a video.
async fn video(
    State(app): State<App>,
    Path(slug): Path<String>,
    Query(which): Query<Which>,
    request: Request,
) -> Result<Response, Refused> {
    let found = app.0.clips.find(&slug).ok_or(api::Error::NotFound)?;
    let path = found.video.clone();
    if let Some(known) = which.v {
        let video = app.reading(move |app| app.open(&found)).await?;
        if video.fingerprint() != known {
            return Err(api::Error::VideoChanged.into());
        }
    }
    let answer = ServeFile::new(path).try_call(request).await.map_err(|error| {
        tracing::error!(slug, %error, "the video cannot be read");
        api::Error::Server
    })?;
    let mut answer = answer.into_response();
    // A slug has only letters, digits and hyphens.
    if which.download.is_some()
        && let Ok(name) = HeaderValue::from_str(&format!("attachment; filename=\"{slug}.mp4\""))
    {
        answer.headers_mut().insert(header::CONTENT_DISPOSITION, name);
    }
    Ok(answer)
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
    app.answer(found).await
}

async fn send_note(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path(slug): Path<String>,
    Json(note): Json<api::SendNote>,
) -> Answer<api::Clip> {
    let found = app.0.clips.find(&slug).ok_or(api::Error::NotFound)?;
    if let Some(problem) = sent_problem(&note) {
        return Err(api::Error::Text(problem).into());
    }
    app.0.store.send_note(&slug, &who, &note)?;
    app.tell(&slug);
    app.answer(found).await
}

async fn open_notes(State(app): State<App>) -> Answer<Vec<api::Note>> {
    Ok(Json(app.0.store.open_notes()?))
}

/// The open notes as soon as nobody has taken one of them, or nothing after [`HOLD`].
async fn wait_for_note(State(app): State<App>) -> Answer<Vec<api::Note>> {
    // Before the first look, so that no note falls between the two.
    let mut changed = app.0.changed.subscribe();
    let end = tokio::time::Instant::now() + HOLD;
    loop {
        let open = app.0.store.open_notes()?;
        if open.iter().any(|note| note.state == NoteState::Sent) {
            return Ok(Json(open));
        }
        // Whoever has missed some changes just looks again.
        if tokio::time::timeout_at(end, changed.recv()).await.is_err() {
            return Ok(Json(Vec::new()));
        }
    }
}

async fn take_note(State(app): State<App>, Path(id): Path<i64>) -> Answer<api::Note> {
    let note = app.0.store.take_note(id)?;
    app.tell(&note.clip);
    Ok(Json(note))
}

async fn answer_note(
    State(app): State<App>,
    Path(id): Path<i64>,
    Json(api::AnswerNote { text }): Json<api::AnswerNote>,
) -> Answer<api::Note> {
    let text = text.trim();
    if let Some(problem) = answer_problem(text) {
        return Err(api::Error::Text(problem).into());
    }
    let note = app.0.store.answer_note(id, text)?;
    app.tell(&note.clip);
    Ok(Json(note))
}

async fn press(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path((slug, service)): Path<(String, String)>,
    Json(api::Press { seen, fingerprint, seen_note, knows_others }): Json<api::Press>,
) -> Answer<api::Clip> {
    let (found, service, proposal) = app.find(&slug, &service)?;
    app.can_go_out(service, &seen, knows_others)?;
    // From here to the end of the upload it is this open file, whatever lies in its place later.
    let (video, found) = app.watched(found, &fingerprint).await?;
    let row = app.0.store.press(
        Of { clip: &slug, service, proposal: &proposal },
        &who,
        &seen,
        seen_note,
    )?;
    app.tell(&slug);
    // From here on it goes out, also when the person closes the page.
    let attempt = Attempt { clip: slug, service, number: row.attempt };
    tokio::spawn(app.clone().publish(attempt, video, row.text));
    app.answer(found).await
}

/// Begins a try to connect YouTube and says where the person has to say yes.
async fn connect(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Json(api::Connect { clip, purpose }): Json<api::Connect>,
) -> Answer<api::Consent> {
    let Some(address) = &app.0.address else { return Err(api::Error::NotConnected.into()) };
    let login = app.0.services.begin_connect(purpose, format!("{address}{BACK}")).await;
    let login = login.map_err(|error| match error {
        NotConnected::Already => api::Error::AlreadyConnected,
        error => {
            tracing::error!(?error, "YouTube cannot be connected");
            api::Error::NotConnected
        }
    })?;
    let address = login.address().map_err(|error| {
        tracing::error!(error, "no address of Google");
        api::Error::Server
    })?;
    let clip = app.0.clips.find(&clip).map(|found| found.slug);
    app.0.tries.begin(&who, login, clip);
    tracing::info!(who, ?purpose, "a try to connect YouTube has begun");
    Ok(Json(api::Consent { address }))
}

/// Here Google sends the person back. Whatever came of it, they are led on to the page, which says
/// it.
async fn come_back(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    back: Result<Query<Back>, QueryRejection>,
) -> Response {
    let back = back.map(|Query(back)| back).unwrap_or_default();
    let Some(one) = app.0.tries.take(&who, &back.state) else {
        tracing::warn!(who, "an answer of Google that belongs to no try of this person");
        return lead_on(&page_after(Purpose::Publish, Returned::NoTry, ""));
    };
    let purpose = one.login.purpose();
    let clip = one.clip.unwrap_or_default();
    // In a task of its own: a code counts once, so it goes on when the browser is gone.
    let finish = tokio::spawn(async move {
        let state = back.state.clone();
        let result = match back.code() {
            Ok(code) => app.0.services.connect(&one.login, &state, &code).await,
            Err(error) => {
                tracing::warn!(who, error, "Google has not let YouTube be connected");
                let is_no = error == "access_denied";
                return if is_no { Returned::Denied } else { Returned::Failed };
            }
        };
        match result {
            Ok(()) => tracing::info!(who, ?purpose, "YouTube is connected"),
            Err(ref error) => tracing::warn!(who, ?purpose, ?error, "YouTube is not connected"),
        }
        if result.is_ok() && purpose == Purpose::Read {
            tokio::spawn(app.clone().read_numbers(None, None));
        }
        // The open pages show it, whichever clip they are at.
        app.tell("");
        match result {
            Ok(()) => Returned::Connected,
            Err(NotConnected::Already) => Returned::Already,
            Err(NotConnected::File(_)) => Returned::NotKept,
            Err(NotConnected::Login(trouble)) => match trouble.why {
                Why::TooMuch => Returned::TooMuch,
                Why::TooLittle => Returned::TooLittle,
                Why::NoChannel => Returned::NoChannel,
                _ => Returned::Failed,
            },
        }
    });
    let returned = finish.await.unwrap_or_else(|error| {
        tracing::error!(%error, "connecting YouTube");
        Returned::Failed
    });
    lead_on(&page_after(purpose, returned, &clip))
}

/// The page at a clip. Without one it is the list, or the overview of the numbers.
fn page_after(purpose: Purpose, returned: Returned, clip: &str) -> String {
    let place = match purpose {
        Purpose::Read if clip.is_empty() => api::OVERVIEW.to_owned(),
        _ => format!("#/{clip}"),
    };
    format!("/?{}={}{place}", purpose.key(), returned.key())
}

async fn looked(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path((slug, service)): Path<(String, String)>,
    Json(looked): Json<api::Looked>,
) -> Answer<api::Clip> {
    // Not `find`: the folder of the clip may be gone, and its result still has to be decided.
    let service = Service::from_key(&service).ok_or(api::Error::NotFound)?;
    let attempt = Attempt { clip: slug.clone(), service, number: looked.attempt };
    let after = app.0.look_after;
    let row = app.0.store.attempt(&attempt)?;
    let mut what = if looked.is_there { Looked::There } else { Looked::Missing };
    // The service is asked before another press is allowed: it may know better by now.
    if !looked.is_there
        && row.state == PostState::Unknown
        && row.wait(after) == 0
        && let Some(place) = row.place
    {
        let mut ask = app.0.asks.ask(&attempt, |asking| {
            tokio::spawn(app.clone().keep_asking(attempt.clone(), place, asking));
        });
        // Longer than this nobody waits, and the question goes on.
        let _ = tokio::time::timeout(ANSWER, ask.wait_for(|ask| ask.is_over())).await;
        let now = *ask.borrow();
        match now.stage {
            Stage::Settled => return app.answer_open(slug).await,
            // It does not know, so the person who has looked decides. One that it still works on is
            // looked at below.
            Stage::Open | Stage::Working => {}
            // The person decides without the service, and has to know that.
            _ if now.is_silent(app.silence()) => {
                if !looked.is_silent {
                    return Err(api::Error::Silent.into());
                }
                what = Looked::MissingAndSilent;
            }
            _ => return Err(api::Error::Busy.into()),
        }
    }
    // Also when this person has not waited for the answer of the service.
    if !looked.is_there && app.is_working(&attempt, &app.0.store.attempt(&attempt)?) {
        return Err(api::Error::Text(STILL_WORKING.into()).into());
    }
    app.0.store.looked(&attempt, &who, what, after)?;
    app.tell(&slug);
    app.answer_open(slug).await
}

/// Takes away a clip that a person has brought and that went nowhere. One that is not from the page
/// stays whatever anybody asks.
async fn discard(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path(slug): Path<String>,
) -> Answer<()> {
    let of = slug.clone();
    app.reading(move |app| {
        let found = app.0.clips.find(&of).ok_or(api::Error::NotFound)?;
        if !app.shown(&found)?.can_discard {
            return Err(api::Error::State(Refusal::InUse));
        }
        app.0.clips.discard(&found).map_err(|error| {
            tracing::error!(%error, clip = of, "it cannot be thrown away");
            api::Error::Server
        })
    })
    .await?;
    tracing::info!(who, clip = slug, "thrown away");
    app.tell(&slug);
    Ok(Json(()))
}

/// What is on the account and did not go out through this page, so that a person can say whether the
/// clip is there already. Nothing of it is stored.
async fn others(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path((slug, service)): Path<(String, String)>,
) -> Answer<Vec<api::Other>> {
    let (_, service, _) = app.find(&slug, &service)?;
    if !service.is_asked_for_others() {
        return Err(api::Error::NotFound.into());
    }
    let all = app.0.services.on_tiktok().await.map_err(|trouble| {
        tracing::warn!(
            who,
            clip = slug,
            ?trouble,
            "asked whether it is there, and the list is not known"
        );
        api::Error::Server
    })?;
    let ours = app.0.store.links(service)?;
    let local = |at| app.0.zone.to_datetime(at);
    let others = all.into_iter().filter(|video| !ours.contains(&video.link)).take(OTHERS);
    let others = others.map(|video| api::Other {
        text: video.text,
        at: video.at.map(local),
        link: video.link,
        picture: video.picture,
    });
    let others: Vec<_> = others.collect();
    // A press or a plan that ends here leaves no other trace.
    tracing::info!(
        who,
        clip = slug,
        service = service.key(),
        count = others.len(),
        "asked whether it is there"
    );
    Ok(Json(others))
}

async fn already(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path((slug, service)): Path<(String, String)>,
    Json(api::Already { attempt }): Json<api::Already>,
) -> Answer<api::Clip> {
    let (found, service, proposal) = app.find(&slug, &service)?;
    let of = Of { clip: &slug, service, proposal: &proposal };
    app.0.store.already_out(of, &who, attempt)?;
    app.tell(&slug);
    app.answer(found).await
}

async fn take_back(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path((slug, service)): Path<(String, String)>,
    Json(api::TakeBack { attempt }): Json<api::TakeBack>,
) -> Answer<api::Clip> {
    let service = Service::from_key(&service).ok_or(api::Error::NotFound)?;
    let attempt = Attempt { clip: slug.clone(), service, number: attempt };
    app.0.store.take_back(&attempt, &who)?;
    app.tell(&slug);
    app.answer_open(slug).await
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

#[cfg(test)]
mod tests {
    #[test]
    fn there_is_no_other_zone_in_the_place_of_ours() {
        assert!(super::zone("Europe/Bratislava").is_ok());
        assert!(super::zone("Europe/Nowhere").is_err());
    }
}
