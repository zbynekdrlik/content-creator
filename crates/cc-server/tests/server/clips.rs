use cc_core::api::Connection;
use cc_core::{Service, State, Text, api};
use futures_util::StreamExt as _;
use reqwest::{Method, StatusCode};
use serde_json::json;

use crate::rig::{ADDRESS, CLIP, FINGERPRINT, Rig, VIDEO, proposal, put_clip};

#[tokio::test]
async fn the_status_has_the_version() {
    let rig = Rig::new().await;
    let (status, told) = rig.ask(Method::GET, "/api/status", &json!(null)).await;
    assert_eq!((status, &told["version"]), (StatusCode::OK, &json!(env!("CARGO_PKG_VERSION"))));
}

#[tokio::test]
async fn clips_are_listed_with_their_proposals() {
    let rig = Rig::new().await;
    let clips = rig.folder.path().join("clips");
    put_clip(rig.folder.path(), "pokazeny");
    std::fs::write(clips.join("pokazeny/clip.json"), "{").unwrap();
    // Neither of these is a clip.
    std::fs::create_dir(clips.join("bez-videa")).unwrap();
    put_clip(rig.folder.path(), "Zlé meno");

    let (_, told) = rig.ask(Method::GET, "/api/clips", &json!(null)).await;
    let told: api::Clips = serde_json::from_value(told).unwrap();
    assert_eq!(told.who, "Manažérka");
    let slugs: Vec<_> = told.clips.iter().map(|clip| (&*clip.slug, clip.is_broken)).collect();
    assert_eq!(slugs, [("pokazeny", true), (CLIP, false)]);
    let post = rig.post(Service::Youtube).await;
    assert_eq!(
        (post.text, post.state, post.connection),
        (proposal(), State::Draft, Connection::Ready)
    );
    assert_eq!(post.account, None);
    assert_eq!(rig.post(Service::Facebook).await.account.as_deref(), Some(ADDRESS));
}

#[tokio::test]
async fn a_saved_text_stays_and_nobody_overwrites_another() {
    let rig = Rig::new().await;
    let new = Text { title: "Nový".into(), text: "Nový popis".into() };
    let path = format!("/api/clips/{CLIP}/youtube");
    let save = |seen: Text, text: &Text| json!({ "seen": seen, "text": text });
    assert_eq!(rig.ask(Method::PUT, &path, &save(proposal(), &new)).await.0, StatusCode::OK);
    assert_eq!(rig.post(Service::Youtube).await.text, new);
    let (status, told) = rig.ask(Method::PUT, &path, &save(proposal(), &proposal())).await;
    assert_eq!((status, &told["why"]), (StatusCode::CONFLICT, &json!("changed")));
    assert_eq!(rig.post(Service::Youtube).await.text, new);

    let audit = rig.app.audit(CLIP, Service::Youtube).unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!((&*audit[0].who, &*audit[0].what, &audit[0].text), ("Manažérka", "saved", &new));
}

#[tokio::test]
async fn a_video_is_given_in_parts() {
    let rig = Rig::new().await;
    let at = format!("{}/api/clips/{CLIP}/video", rig.base);
    let whole = rig.http.get(&at).send().await.unwrap();
    assert_eq!(whole.headers()["accept-ranges"], "bytes");
    assert_eq!(whole.headers()["content-type"], "video/mp4");
    let part = rig.http.get(&at).header("range", "bytes=2-4").send().await.unwrap();
    assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(part.headers()["content-range"], "bytes 2-4/10");
    assert_eq!(part.text().await.unwrap(), "234");
}

#[tokio::test]
async fn nothing_outside_the_folder_is_given() {
    let rig = Rig::new().await;
    for slug in ["..", "%2e%2e", "..%2fclips%2fprvy-klip", "nie-je"] {
        let at = format!("{}/api/clips/{slug}/video", rig.base);
        assert_ne!(rig.http.get(at).send().await.unwrap().status(), StatusCode::OK, "{slug}");
    }
    let (status, _) = rig
        .ask(
            Method::POST,
            "/api/clips/nie-je/youtube/publish",
            &json!({ "seen": proposal(), "fingerprint": "", "seen_note": 0 }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_video_is_the_one_that_the_page_knows() {
    let rig = Rig::new().await;
    let at = |more: &str| format!("{}/api/clips/{CLIP}/video?{more}", rig.base);
    let get = async |more: &str| rig.http.get(at(more)).send().await.unwrap();
    assert_eq!(get(&format!("v={FINGERPRINT}")).await.status(), StatusCode::OK);
    assert_eq!(get("v=another").await.status(), StatusCode::CONFLICT);
    let kept = get("download=1").await;
    assert_eq!(kept.headers()["content-disposition"], "attachment; filename=\"prvy-klip.mp4\"");
    assert_eq!(kept.bytes().await.unwrap(), VIDEO);
}

#[tokio::test]
async fn the_page_is_not_put_into_another_one() {
    let rig = Rig::new().await;
    for path in ["/", "/api/clips", "/api/status", "/nothing"] {
        let answer = rig.http.get(format!("{}{path}", rig.base)).send().await.unwrap();
        assert_eq!(answer.headers()["content-security-policy"], "frame-ancestors 'none'", "{path}");
        assert_eq!(answer.headers()["x-frame-options"], "DENY", "{path}");
    }
}

#[tokio::test]
async fn the_page_of_somebody_else_is_not_answered() {
    let rig = Rig::new().await;
    let from = async |origin: &str| {
        let request = tokio_tungstenite::tungstenite::http::Request::builder()
            .uri(format!("{}/api/changes", rig.base.replace("http", "ws")))
            .header("host", rig.base.trim_start_matches("http://"))
            .header("origin", origin)
            .header("connection", "Upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==");
        tokio_tungstenite::connect_async(request.body(()).unwrap()).await.is_ok()
    };
    assert!(from(&rig.base).await);
    assert!(!from("https://example.org").await);
    assert!(!from("null").await);
    let at = format!("{}/api/clips", rig.base);
    let other = rig.http.get(at).header("origin", "https://example.org").send().await.unwrap();
    assert_eq!(other.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_change_is_told_at_once() {
    let rig = Rig::new().await;
    let at = format!("{}/api/changes", rig.base.replace("http", "ws"));
    let (mut socket, _) = tokio_tungstenite::connect_async(at).await.unwrap();
    rig.press(Service::Youtube, &proposal()).await;
    // It goes on its way, and it is out.
    for _ in 0..2 {
        assert_eq!(socket.next().await.unwrap().unwrap().into_text().unwrap(), CLIP);
    }
    assert_eq!(rig.post(Service::Youtube).await.state, State::Published);
}
