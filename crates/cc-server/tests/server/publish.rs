use cc_core::{Refusal, Service, State, Text, api};
use cc_fake::Mode;
use cc_server::Door;
use reqwest::{Method, StatusCode};
use serde_json::json;

use crate::rig::{CLIP, Rig, proposal};

fn of(service: Service) -> Text {
    if service.has_title() { proposal() } else { Text { title: String::new(), ..proposal() } }
}

fn why(told: serde_json::Value) -> api::Error {
    serde_json::from_value(told).unwrap()
}

#[tokio::test]
async fn a_press_publishes_and_is_written_down() {
    let rig = Rig::new().await;
    for service in Service::ALL {
        assert_eq!(rig.press(service, &of(service)).await.0, StatusCode::OK);
        assert_eq!(rig.result(service).await.state, State::Published);
        let audit = rig.store().audit(CLIP, service).unwrap();
        let what: Vec<_> = audit.iter().map(|a| (&*a.who, &*a.what)).collect();
        assert_eq!(what, [("Manažérka", "pressed"), ("server", "published")]);
        assert!(audit[1].answer.is_some());
    }
    assert_eq!(rig.fake.published().len(), 3);
}

#[tokio::test]
async fn many_presses_publish_once() {
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Slow);
    let text = proposal();
    let press = || rig.press(Service::Youtube, &text);
    let all = tokio::join!(press(), press(), press(), press());
    let mut all = [all.0.0, all.1.0, all.2.0, all.3.0];
    all.sort();
    assert_eq!(
        all,
        [StatusCode::OK, StatusCode::CONFLICT, StatusCode::CONFLICT, StatusCode::CONFLICT]
    );
    let (_, told) = press().await;
    assert_eq!(why(told), api::Error::State(Refusal::AlreadyPublishing));
    assert_eq!(rig.result(Service::Youtube).await.state, State::Published);
    let (_, told) = press().await;
    assert_eq!(why(told), api::Error::State(Refusal::AlreadyPublished));
    assert_eq!(rig.fake.published().len(), 1);
}

#[tokio::test]
async fn a_refusal_can_be_mended_and_pressed_again() {
    let rig = Rig::new().await;
    rig.fake.behave("instagram", Mode::Refuse);
    let text = of(Service::Instagram);
    rig.press(Service::Instagram, &text).await;
    let post = rig.result(Service::Instagram).await;
    assert_eq!((post.state, post.note.as_deref()), (State::Failed, Some("Služba video odmietla.")));
    rig.fake.behave("instagram", Mode::Good);
    rig.press(Service::Instagram, &text).await;
    assert_eq!(rig.result(Service::Instagram).await.state, State::Published);
    assert_eq!(rig.fake.published().len(), 1);
}

#[tokio::test]
async fn after_an_unknown_result_somebody_has_to_look() {
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Lost);
    rig.press(Service::Youtube, &proposal()).await;
    assert_eq!(rig.result(Service::Youtube).await.state, State::Unknown);
    let (status, told) = rig.press(Service::Youtube, &proposal()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(why(told), api::Error::State(Refusal::LookFirst));
    assert_eq!(rig.fake.published().len(), 1);

    let looked = format!("/api/clips/{CLIP}/youtube/looked");
    assert_eq!(
        rig.ask(Method::POST, &looked, &json!({ "is_there": true })).await.0,
        StatusCode::OK
    );
    assert_eq!(rig.post(Service::Youtube).await.state, State::Published);
    let again = rig.ask(Method::POST, &looked, &json!({ "is_there": false })).await;
    assert_eq!(again.0, StatusCode::CONFLICT);
}

#[tokio::test]
async fn nothing_goes_out_that_nobody_saw_or_that_breaks_a_rule() {
    let rig = Rig::new().await;
    let other = Text { text: "Iný".into(), ..proposal() };
    assert_eq!(why(rig.press(Service::Youtube, &other).await.1), api::Error::Changed);
    let empty = Text { title: String::new(), ..proposal() };
    let (status, _) = rig.press(Service::Youtube, &empty).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(rig.fake.published(), []);
}

#[tokio::test]
async fn without_an_account_nothing_is_pressed() {
    let rig = Rig::with(Door::Open("Ja".into()), false).await;
    for service in Service::ALL {
        assert!(!rig.post(service).await.is_connected);
        assert_eq!(why(rig.press(service, &of(service)).await.1), api::Error::NotConnected);
        assert_eq!(rig.post(service).await.state, State::Draft);
    }
}
