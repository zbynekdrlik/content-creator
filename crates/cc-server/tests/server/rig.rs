use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use cc_core::{Service, State, Text, api};
use cc_fake::Fake;
use cc_publish::{Services, Settings};
use cc_server::{App, Clips, Clock, Door, Store, Uploads};
use jiff::{SignedDuration, Timestamp};
use reqwest::{Client, Method, StatusCode};
use serde_json::Value;
use tempfile::TempDir;
use wstack_push::{Key, Push};

pub const VIDEO: &[u8] = b"0123456789";
/// Its SHA-256.
pub const FINGERPRINT: &str = "84d89877f0d4041efb6bf91a16f0248f2fd573e6af05c19f96bedb9f882f7882";
pub const CLIP: &str = "prvy-klip";
pub const ADDRESS: &str = "https://example.org/nasa-stranka";
/// Where the page is for people.
pub const PAGE: &str = "https://klipy.example";

static BEGUN: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The clock of the plans in every test: it begins at noon of a day in January, far from the days on
/// which the clocks change.
pub fn now() -> Timestamp {
    let noon: Timestamp = "2027-01-15T11:00:00Z".parse().unwrap();
    noon + SignedDuration::try_from(BEGUN.elapsed()).unwrap()
}

pub struct Rig {
    pub fake: Fake,
    pub base: String,
    pub http: Client,
    pub app: App,
    pub settings: Settings,
    pub folder: TempDir,
    /// How many seconds the clock of the plans is ahead of [`now`].
    pub ahead: Arc<AtomicI64>,
}

async fn listen(router: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    base
}

pub fn proposal() -> Text {
    Text { title: "Názov".into(), text: "Návrh #viera".into() }
}

pub fn put_clip(folder: &Path, slug: &str) {
    let clip = folder.join("clips").join(slug);
    std::fs::create_dir_all(&clip).unwrap();
    std::fs::write(clip.join("clip.mp4"), VIDEO).unwrap();
    let file = serde_json::json!({ "title": "Prvý klip", "texts": {
        "instagram": { "text": "Návrh #viera" },
        "facebook": { "text": "Návrh #viera" },
        "youtube": proposal(),
        "tiktok": { "text": "Návrh #viera" },
    }});
    std::fs::write(clip.join("clip.json"), file.to_string()).unwrap();
}

/// The fake is the service of the phones too.
pub fn phones_at(settings: &Settings) -> String {
    settings.graph.strip_suffix("/graph").unwrap().to_owned()
}

/// What is in `folder` as it is now, for the next server: the first one still holds its own data.
pub fn copy_of(folder: &Path) -> TempDir {
    let copy = tempfile::tempdir().unwrap();
    for part in ["clips", "accounts", "page"] {
        std::os::unix::fs::symlink(folder.join(part), copy.path().join(part)).unwrap();
    }
    std::fs::create_dir(copy.path().join("data")).unwrap();
    for file in ["data/content-creator.db", "data/content-creator.db-wal"] {
        std::fs::copy(folder.join(file), copy.path().join(file)).unwrap();
    }
    copy
}

impl Rig {
    pub async fn with(door: Door, is_connected: bool) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        put_clip(at, CLIP);
        std::fs::create_dir(at.join("page")).unwrap();
        std::fs::write(at.join("page/index.html"), "the page").unwrap();
        let accounts = at.join("accounts");
        if is_connected {
            cc_fake::connect(&accounts).unwrap();
        }
        let fake = Fake::default();
        let base = listen(fake.clone().router()).await;
        let settings = Settings { is_facebook_on: true, ..Settings::all_at(&base) };
        Self::start(door, fake, settings, folder).await
    }

    /// A server on what is in the folder.
    pub async fn start(door: Door, fake: Fake, settings: Settings, folder: TempDir) -> Self {
        Self::waiting(door, fake, settings, folder, Duration::from_mins(30)).await
    }

    /// `look_after` is how long nobody can say that a video is not there.
    pub async fn waiting(
        door: Door,
        fake: Fake,
        settings: Settings,
        folder: TempDir,
        look_after: Duration,
    ) -> Self {
        Self::at(Some(PAGE), door, fake, settings, folder, look_after).await
    }

    /// `address` is the public one of the page.
    pub async fn at(
        address: Option<&str>,
        door: Door,
        fake: Fake,
        settings: Settings,
        folder: TempDir,
        look_after: Duration,
    ) -> Self {
        let often = Duration::from_millis(20);
        Self::waking(address, door, fake, settings, folder, (look_after, often)).await
    }

    /// One that looks at its plans only when it has to: by itself not before an hour is over.
    pub async fn sleepy() -> Self {
        let Self { fake, settings, folder, .. } = Self::new().await;
        std::fs::rename(folder.path().join("data"), folder.path().join("old")).unwrap();
        let door = Door::Open("Manažérka".into());
        let times = (Duration::from_mins(30), Duration::from_hours(1));
        Self::waking(None, door, fake, settings, folder, times).await
    }

    async fn waking(
        address: Option<&str>,
        door: Door,
        fake: Fake,
        settings: Settings,
        folder: TempDir,
        (look_after, wake): (Duration, Duration),
    ) -> Self {
        let at = folder.path();
        let services = Services::new(Some(at.join("accounts")), settings.clone()).unwrap();
        let address = address.map(ToOwned::to_owned);
        let addresses = [(Service::Facebook, ADDRESS.to_owned())].into();
        let store = Store::open(&at.join("data")).unwrap();
        let clips = Clips::new(at.join("clips"));
        let app = App::new(door, clips, store, services, addresses, address, look_after).unwrap();
        let ahead = Arc::new(AtomicI64::new(0));
        let shift = ahead.clone();
        let now = move || now() + SignedDuration::from_secs(shift.load(Ordering::SeqCst));
        // H.264 on the processor: the machines of the tests have no graphics card.
        let encoder = ["-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac"];
        let encoder = encoder.map(Into::into).to_vec();
        let uploads = Uploads::new(at.join("data/uploads"), at.join("clips"), encoder).unwrap();
        let app = app.with_clock(Clock::new(now, wake)).with_uploads(uploads);
        let key = Key::open(&at.join("data/push.key")).unwrap();
        let phones = phones_at(&settings);
        let app = app.with_push(Push::new(key, PAGE).unwrap().also(&phones), Some(phones));
        let base = listen(app.clone().router(&at.join("page"))).await;
        Self { fake, base, http: Client::new(), app, settings, folder, ahead }
    }

    pub async fn new() -> Self {
        Self::with(Door::Open("Manažérka".into()), true).await
    }

    pub async fn ask(&self, how: Method, path: &str, body: &Value) -> (StatusCode, Value) {
        let request = self.http.request(how, format!("{}{path}", self.base)).json(body);
        let answer = request.send().await.unwrap();
        (answer.status(), answer.json().await.unwrap_or_default())
    }

    pub async fn press(&self, service: Service, text: &Text) -> (StatusCode, Value) {
        let path = format!("/api/clips/{CLIP}/{}/publish", service.key());
        self.ask(
            Method::POST,
            &path,
            &serde_json::json!({ "seen": text, "fingerprint": FINGERPRINT, "seen_note": 0,
                "knows_others": true }),
        )
        .await
    }

    pub async fn post(&self, service: Service) -> api::Post {
        let at = format!("{}/api/clips/{CLIP}", self.base);
        let clip: api::Clip = self.http.get(at).send().await.unwrap().json().await.unwrap();
        clip.posts.into_iter().find(|post| post.service == service).unwrap()
    }

    /// Of the video of the first clip as it is now.
    pub async fn fingerprint(&self) -> Option<String> {
        let at = format!("{}/api/clips/{CLIP}", self.base);
        let clip: api::Clip = self.http.get(at).send().await.unwrap().json().await.unwrap();
        clip.fingerprint
    }

    /// When it is not on its way any more.
    pub async fn result(&self, service: Service) -> api::Post {
        for _ in 0..500 {
            let post = self.post(service).await;
            if post.state != State::Publishing {
                return post;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("it is still on its way after ten seconds");
    }
}
