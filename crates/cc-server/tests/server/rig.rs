use std::path::Path;
use std::time::Duration;

use cc_core::{Service, State, Text, api};
use cc_fake::Fake;
use cc_publish::{Services, Settings};
use cc_server::{App, Clips, Door, Store};
use reqwest::{Client, Method, StatusCode};
use serde_json::Value;
use tempfile::TempDir;

pub const CLIP: &str = "prvy-klip";
pub const ADDRESS: &str = "https://example.org/nasa-stranka";

pub struct Rig {
    pub fake: Fake,
    pub base: String,
    pub http: Client,
    pub folder: TempDir,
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
    std::fs::write(clip.join("clip.mp4"), b"0123456789").unwrap();
    let file = serde_json::json!({ "title": "Prvý klip", "texts": {
        "instagram": { "text": "Návrh #viera" },
        "facebook": { "text": "Návrh #viera" },
        "youtube": proposal(),
        "tiktok": { "text": "Návrh #viera" },
    }});
    std::fs::write(clip.join("clip.json"), file.to_string()).unwrap();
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
        let settings = Settings::all_at(&listen(fake.clone().router()).await);
        let services = Services::new(Some(accounts), settings).unwrap();
        let addresses = [(Service::Facebook, ADDRESS.to_owned())].into();
        let store = Store::open(&at.join("db")).unwrap();
        let app = App::new(door, Clips::new(at.join("clips")), store, services, addresses).unwrap();
        let base = listen(app.router(&at.join("page"))).await;
        Self { fake, base, http: Client::new(), folder }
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
        self.ask(Method::POST, &path, &serde_json::json!({ "seen": text })).await
    }

    pub async fn post(&self, service: Service) -> api::Post {
        let at = format!("{}/api/clips/{CLIP}", self.base);
        let clip: api::Clip = self.http.get(at).send().await.unwrap().json().await.unwrap();
        clip.posts.into_iter().find(|post| post.service == service).unwrap()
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

    pub fn store(&self) -> Store {
        Store::open(&self.folder.path().join("db")).unwrap()
    }
}
