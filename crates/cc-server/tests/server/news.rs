//! Notifications, from a change of a clip to what a phone reads.

use std::time::Duration;

use axum::http::StatusCode as Answer;
use cc_core::Service;
use cc_server::Pace;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use wstack_push::Device;

use crate::rig::{CLIP, Rig, phones_at, proposal, put_clip};

/// A server that looks for news, with one phone.
async fn rig() -> (Rig, Device) {
    let rig = Rig::new().await;
    rig.app.begin_news(Pace::of_tests());
    let device = rig.fake.phone(&phones_at(&rig.settings), "jana");
    let answer = rig.ask(Method::POST, "/api/notifications/on", &json!(device)).await;
    assert_eq!(answer.0, StatusCode::OK);
    // What is there at the first look is not new.
    tokio::time::sleep(Duration::from_millis(600)).await;
    (rig, device)
}

/// The title, the text and the address of what the phone has got, as soon as there are so many.
async fn got(rig: &Rig, count: usize) -> Vec<(String, String, String)> {
    for _ in 0..250 {
        if rig.fake.notes("jana").len() >= count {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let notes = rig.fake.notes("jana").into_iter();
    notes.map(|note| (note.title, note.text, note.open.unwrap_or_default())).collect()
}

fn one(title: &str, text: &str, slug: &str) -> (String, String, String) {
    (title.into(), text.into(), format!("/#/{slug}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_hears_of_a_new_clip_an_edit_and_a_press() {
    let (rig, _) = rig().await;
    assert_eq!(got(&rig, 0).await, []);
    put_clip(rig.folder.path(), "druhy");
    let mut all = vec![one("Pribudlo nové video", "Prvý klip", "druhy")];
    assert_eq!(got(&rig, 1).await, all);

    let video = rig.folder.path().join("clips").join(CLIP).join("clip.mp4");
    let fresh = video.with_extension("new");
    std::fs::write(&fresh, b"another one").unwrap();
    std::fs::rename(fresh, video).unwrap();
    all.push(one("Nová verzia videa", "Prvý klip", CLIP));
    assert_eq!(got(&rig, 2).await, all);

    let press = json!({ "seen": proposal(), "knows_others": true, "seen_note": 0,
        "fingerprint": rig.fingerprint().await });
    let path = format!("/api/clips/{CLIP}/{}/publish", Service::Youtube.key());
    assert_eq!(rig.ask(Method::POST, &path, &press).await.0, StatusCode::OK);
    all.push(one("Video je zverejnené", "Prvý klip: YouTube Shorts", CLIP));
    assert_eq!(got(&rig, 3).await, all);
    // And nothing twice.
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(got(&rig, 4).await, all);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_is_off_or_gone_hears_nothing() {
    let (rig, device) = rig().await;
    let off = json!({ "endpoint": device.endpoint });
    assert_eq!(rig.ask(Method::POST, "/api/notifications/off", &off).await.0, StatusCode::OK);
    put_clip(rig.folder.path(), "druhy");
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(got(&rig, 0).await, []);

    let sent = |rig: &Rig| rig.fake.calls().iter().filter(|c| *c == "POST /push/{name}").count();
    assert_eq!(rig.ask(Method::POST, "/api/notifications/on", &json!(device)).await.0, 200);
    rig.fake.refuse_phones(Some(Answer::GONE));
    for slug in ["treti", "stvrty"] {
        put_clip(rig.folder.path(), slug);
        tokio::time::sleep(Duration::from_millis(800)).await;
    }
    // The service has said that it is gone, so it is not asked again.
    assert_eq!(sent(&rig), 1);
}

#[tokio::test]
async fn only_a_known_service_is_written_to() {
    let rig = Rig::new().await;
    let (status, key) = rig.ask(Method::GET, "/api/notifications", &Value::Null).await;
    assert_eq!((status, key["key"].as_str().map(str::len)), (StatusCode::OK, Some(87)));
    let good = rig.fake.phone(&phones_at(&rig.settings), "jana");
    for endpoint in [
        "http://127.0.0.1:1/push/jana",
        "https://example.org/x",
        "file:///etc",
        "",
        // A real one, which no test may reach.
        "https://fcm.googleapis.com/fcm/send/x",
    ] {
        let bad = Device { endpoint: endpoint.into(), ..good.clone() };
        let answer = rig.ask(Method::POST, "/api/notifications/on", &json!(bad)).await;
        assert_eq!(answer.0, StatusCode::UNPROCESSABLE_ENTITY, "{endpoint}");
    }
    let worker = rig.http.get(format!("{}/wstack-push.js", rig.base)).send().await.unwrap();
    assert_eq!(worker.headers()["content-type"], "text/javascript");
}
