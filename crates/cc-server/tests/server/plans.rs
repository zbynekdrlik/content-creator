//! Publishing at a time that a person has chosen. The clock of the plans is moved by the tests.

use std::sync::atomic::Ordering;
use std::time::Duration;

use cc_core::api::Plan;
use cc_core::plan::PlanState;
use cc_core::{Refusal, Service, State, Text, api};
use cc_fake::Mode;
use cc_publish::Settings;
use cc_server::Door;
use futures_util::StreamExt as _;
use jiff::SignedDuration;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::rig::{CLIP, FINGERPRINT, Rig, copy_of, now, proposal, put_clip};

const HOUR: i64 = 60 * 60;
const YOUTUBE: Service = Service::Youtube;

/// The time on the wall in so many seconds.
fn wall(seconds: i64) -> DateTime {
    let at = now() + SignedDuration::from_secs(seconds);
    TimeZone::get("Europe/Bratislava").unwrap().to_datetime(at)
}

fn why(told: Value) -> api::Error {
    serde_json::from_value(told).unwrap()
}

fn refused(refusal: Refusal) -> api::Error {
    api::Error::State(refusal)
}

async fn say(rig: &Rig, what: &str, body: &Value) -> (StatusCode, Value) {
    rig.ask(Method::POST, &format!("/api/clips/{CLIP}/youtube/{what}"), body).await
}

fn wish(at: DateTime) -> Value {
    json!({ "seen": proposal(), "fingerprint": FINGERPRINT, "at": at, "visibility": "public",
            "seen_note": 0 })
}

async fn plan(rig: &Rig) -> Option<Plan> {
    rig.post(YOUTUBE).await.plan
}

/// Plans the clip on YouTube in so many seconds and says the number of the plan.
async fn planned(rig: &Rig, seconds: i64) -> i64 {
    let mut wish = wish(wall(seconds));
    // As the page does: with the newest note that it shows.
    let clip = rig.ask(Method::GET, &format!("/api/clips/{CLIP}"), &json!(null)).await.1;
    wish["seen_note"] = json!(clip["notes"][0]["id"].as_i64().unwrap_or(0));
    let (status, told) = say(rig, "plan", &wish).await;
    assert_eq!(status, StatusCode::OK, "{told}");
    plan(rig).await.unwrap().number
}

fn go(rig: &Rig, ahead: i64) {
    rig.ahead.store(ahead, Ordering::SeqCst);
}

/// Long enough for many looks at the plans.
async fn a_while() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

async fn until(what: &str, is_so: impl AsyncFn() -> bool) {
    for _ in 0..500 {
        if is_so().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("not in ten seconds: {what}");
}

async fn missed(rig: &Rig) -> String {
    let is_missed = async || plan(rig).await.is_some_and(|plan| plan.state == PlanState::Missed);
    until("the plan is missed", is_missed).await;
    assert_eq!(rig.fake.published(), []);
    let post = rig.post(YOUTUBE).await;
    assert_eq!((post.state, post.attempt), (State::Draft, 0));
    post.plan.unwrap().why.unwrap()
}

fn audit(rig: &Rig) -> Vec<(String, String)> {
    let all = rig.app.audit(CLIP, YOUTUBE).unwrap().into_iter();
    all.map(|line| (line.who, line.what)).collect()
}

fn lines(all: &[(&str, &str)]) -> Vec<(String, String)> {
    all.iter().map(|(who, what)| ((*who).into(), (*what).into())).collect()
}

/// The next server on what the first one has left behind.
async fn next(rig: &Rig) -> Rig {
    let copy = copy_of(rig.folder.path());
    let door = Door::Open("Ja".into());
    let next = Rig::start(door, rig.fake.clone(), rig.settings.clone(), copy).await;
    next.ahead.store(rig.ahead.load(Ordering::SeqCst), Ordering::SeqCst);
    next
}

#[tokio::test]
async fn a_plan_goes_out_at_its_time_and_once() {
    let rig = Rig::new().await;
    rig.app.begin_plans();
    let at = wall(HOUR);
    assert_eq!(say(&rig, "plan", &wish(at)).await.0, StatusCode::OK);
    let told = plan(&rig).await.unwrap();
    assert_eq!((told.state, &*told.who, told.why), (PlanState::Waiting, "Manažérka", None));
    assert!(at.duration_since(told.at).abs() < SignedDuration::from_secs(1));
    go(&rig, HOUR - 30);
    a_while().await;
    assert_eq!(rig.fake.published(), []);

    go(&rig, HOUR + 1);
    until("it is out", async || rig.post(YOUTUBE).await.state == State::Published).await;
    let out = rig.fake.published();
    assert_eq!((out.len(), &*out[0].title, &*out[0].text), (1, "Názov", "Návrh #viera"));
    let told = plan(&rig).await.unwrap();
    assert_eq!((told.state, told.late), (PlanState::Begun, None));
    // Whatever the clock does now.
    for ahead in [0, HOUR + 2, 3 * HOUR, HOUR] {
        go(&rig, ahead);
        a_while().await;
    }
    assert_eq!(rig.fake.published().len(), 1);
    let told = [
        ("Manažérka", "plan: made"),
        ("server", "plan: begun"),
        ("Manažérka", "pressed"),
        ("server", "published"),
    ];
    assert_eq!(audit(&rig), lines(&told));
}

#[tokio::test]
async fn while_it_waits_nothing_else_is_done_with_the_post() {
    let rig = Rig::new().await;
    let number = planned(&rig, HOUR).await;
    let planned = refused(Refusal::Planned);
    let (status, told) = rig.press(YOUTUBE, &proposal()).await;
    assert_eq!((status, why(told)), (StatusCode::CONFLICT, planned.clone()));
    let text = Text { text: "Iný".into(), ..proposal() };
    let save = json!({ "seen": proposal(), "text": text });
    let at = format!("/api/clips/{CLIP}/youtube");
    assert_eq!(why(rig.ask(Method::PUT, &at, &save).await.1), planned);
    assert_eq!(why(say(&rig, "plan", &wish(wall(HOUR))).await.1), planned);

    assert_eq!(say(&rig, "plan/cancel", &json!({ "plan": number })).await.0, StatusCode::OK);
    let post = rig.post(YOUTUBE).await;
    assert_eq!((post.state, post.plan), (State::Draft, None));
    let again = say(&rig, "plan/cancel", &json!({ "plan": number })).await;
    assert_eq!((again.0, why(again.1)), (StatusCode::CONFLICT, refused(Refusal::OldPlan)));
    assert_eq!(rig.press(YOUTUBE, &proposal()).await.0, StatusCode::OK);
    assert_eq!(rig.result(YOUTUBE).await.state, State::Published);
}

#[tokio::test]
async fn a_cancelled_plan_does_not_go_out() {
    let rig = Rig::new().await;
    rig.app.begin_plans();
    let number = planned(&rig, HOUR).await;
    say(&rig, "plan/cancel", &json!({ "plan": number })).await;
    go(&rig, HOUR + 1);
    a_while().await;
    assert_eq!(rig.fake.published(), []);
    assert_eq!(
        audit(&rig),
        lines(&[("Manažérka", "plan: made"), ("Manažérka", "plan: cancelled")])
    );
}

#[tokio::test]
async fn a_moved_plan_goes_out_at_the_new_time() {
    let rig = Rig::new().await;
    rig.app.begin_plans();
    let number = planned(&rig, 5 * HOUR).await;
    // Sooner, so the one that sleeps has to be woken.
    let earlier = json!({ "plan": number, "at": wall(HOUR), "seen_note": 0 });
    assert_eq!(say(&rig, "plan/move", &earlier).await.0, StatusCode::OK);
    // A window that still shows the first time.
    assert_eq!(why(say(&rig, "plan/move", &earlier).await.1), refused(Refusal::OldPlan));
    let past =
        json!({ "plan": plan(&rig).await.unwrap().number, "at": wall(-HOUR), "seen_note": 0 });
    assert_eq!(say(&rig, "plan/move", &past).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    go(&rig, HOUR + 1);
    until("it is out", async || rig.post(YOUTUBE).await.state == State::Published).await;
    go(&rig, 5 * HOUR + 1);
    a_while().await;
    assert_eq!(rig.fake.published().len(), 1);
}

#[tokio::test]
async fn after_the_publishing_has_begun_a_plan_is_not_cancelled() {
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Slow);
    rig.app.begin_plans();
    let number = planned(&rig, HOUR).await;
    go(&rig, HOUR + 1);
    until("it has begun", async || rig.post(YOUTUBE).await.state == State::Publishing).await;
    let on_its_way = refused(Refusal::AlreadyPublishing);
    let (cancel, shift) = (
        json!({ "plan": number }),
        json!({ "plan": number, "at": wall(9 * HOUR), "seen_note": 0 }),
    );
    assert_eq!(why(say(&rig, "plan/cancel", &cancel).await.1), on_its_way);
    assert_eq!(why(say(&rig, "plan/move", &shift).await.1), on_its_way);
    assert_eq!(rig.result(YOUTUBE).await.state, State::Published);
    let told = why(say(&rig, "plan/cancel", &cancel).await.1);
    assert_eq!(told, refused(Refusal::AlreadyPublished));
}

#[tokio::test]
async fn a_restart_neither_loses_a_plan_nor_sends_it_twice() {
    let rig = Rig::new().await;
    planned(&rig, HOUR).await;
    // Before the time.
    let second = next(&rig).await;
    second.app.begin().unwrap();
    second.app.begin_plans();
    assert_eq!(plan(&second).await.unwrap().state, PlanState::Waiting);
    a_while().await;
    assert_eq!(rig.fake.published(), []);
    go(&second, HOUR + 1);
    until("it is out", async || second.post(YOUTUBE).await.state == State::Published).await;
    // After it.
    let third = next(&second).await;
    third.app.begin().unwrap();
    third.app.begin_plans();
    a_while().await;
    assert_eq!(third.post(YOUTUBE).await.state, State::Published);
    assert_eq!(rig.fake.published().len(), 1);
}

/// The server ends while the video is on its way.
#[tokio::test]
async fn a_restart_in_the_middle_asks_the_service_and_does_not_send_again() {
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Lost);
    rig.app.begin_plans();
    planned(&rig, HOUR).await;
    go(&rig, HOUR + 1);
    until("it has begun", async || rig.post(YOUTUBE).await.attempt == 1).await;
    let second = next(&rig).await;
    second.app.begin().unwrap();
    second.app.begin_plans();
    assert_eq!(second.post(YOUTUBE).await.state, State::Unknown);
    until("it is out", async || rig.fake.published().len() == 1).await;
    a_while().await;
    assert_eq!(rig.fake.published().len(), 1);
}

#[tokio::test]
async fn an_hour_late_it_still_goes_out_and_the_page_says_so() {
    let rig = Rig::new().await;
    planned(&rig, HOUR).await;
    // Meanwhile no server was there.
    let second = next(&rig).await;
    go(&second, 2 * HOUR);
    second.app.begin_plans();
    until("it is out", async || second.post(YOUTUBE).await.state == State::Published).await;
    let told = plan(&second).await.unwrap();
    let late = told.late.unwrap().duration_since(told.at);
    assert!((HOUR - 5..=HOUR + 5).contains(&late.as_secs()), "{late}");
}

#[tokio::test]
async fn three_hours_late_nothing_goes_out_by_itself() {
    let rig = Rig::new().await;
    planned(&rig, HOUR).await;
    let second = next(&rig).await;
    go(&second, 4 * HOUR);
    second.app.begin_plans();
    assert!(missed(&second).await.contains("viac ako 2 hodiny"));
    // Also not when the clock goes back.
    go(&second, HOUR + 1);
    a_while().await;
    assert_eq!(rig.fake.published(), []);
    let told = [("Manažérka", "plan: made"), ("server", "plan: not out")];
    assert_eq!(audit(&second), lines(&told));
    // The person decides.
    planned(&second, 2 * HOUR).await;
    go(&second, 2 * HOUR + 1);
    until("it is out", async || second.post(YOUTUBE).await.state == State::Published).await;
    assert_eq!(rig.fake.published().len(), 1);
}

#[tokio::test]
async fn another_video_does_not_go_out() {
    let rig = Rig::new().await;
    rig.app.begin_plans();
    planned(&rig, HOUR).await;
    let clip = rig.folder.path().join("clips").join(CLIP);
    std::fs::write(clip.join("new"), "another video").unwrap();
    std::fs::rename(clip.join("new"), clip.join("clip.mp4")).unwrap();
    // The page says it before the time.
    assert!(plan(&rig).await.unwrap().why.unwrap().contains("Video sa od naplánovania zmenilo"));
    go(&rig, HOUR + 1);
    assert!(missed(&rig).await.contains("Video sa od naplánovania zmenilo"));
    // With what the person has seen it can be published after all.
    put_clip(rig.folder.path(), CLIP);
    assert_eq!(rig.press(YOUTUBE, &proposal()).await.0, StatusCode::OK);
    let post = rig.result(YOUTUBE).await;
    assert_eq!((post.state, post.plan), (State::Published, None));
}

#[tokio::test]
async fn another_text_does_not_go_out() {
    let rig = Rig::new().await;
    rig.app.begin_plans();
    planned(&rig, HOUR).await;
    let file =
        json!({ "title": "Prvý klip", "texts": { "youtube": { "title": "Iný", "text": "x" } } });
    let at = rig.folder.path().join("clips").join(CLIP).join("clip.json");
    std::fs::write(&at, file.to_string()).unwrap();
    go(&rig, HOUR + 1);
    assert!(missed(&rig).await.contains("Text sa od naplánovania zmenil"));
}

#[tokio::test]
async fn a_clip_whose_folder_is_gone_says_what_became_of_its_plan() {
    let rig = Rig::new().await;
    rig.app.begin_plans();
    planned(&rig, HOUR).await;
    std::fs::remove_dir_all(rig.folder.path().join("clips").join(CLIP)).unwrap();
    let all = async || rig.ask(Method::GET, "/api/clips", &json!(null)).await.1["clips"].clone();
    let shown = all().await;
    assert_eq!((&shown[0]["slug"], &shown[0]["is_gone"]), (&json!(CLIP), &json!(true)));
    assert_eq!(shown[0]["posts"][0]["plan"]["state"], json!("waiting"));
    go(&rig, 3 * HOUR + 1);
    assert!(missed(&rig).await.contains("Video na serveri nie je"));
    assert_eq!(all().await[0]["posts"][0]["plan"]["state"], json!("missed"));
}

#[tokio::test]
async fn a_plan_of_a_clip_without_its_folder_can_be_cancelled() {
    let rig = Rig::new().await;
    let number = planned(&rig, HOUR).await;
    std::fs::remove_dir_all(rig.folder.path().join("clips").join(CLIP)).unwrap();
    assert_eq!(say(&rig, "plan/cancel", &json!({ "plan": number })).await.0, StatusCode::OK);
    assert_eq!(rig.ask(Method::GET, "/api/clips", &json!(null)).await.1["clips"], json!([]));
}

#[tokio::test]
async fn without_the_account_nothing_goes_out() {
    let rig = Rig::new().await;
    rig.app.begin_plans();
    planned(&rig, HOUR).await;
    std::fs::remove_file(rig.folder.path().join("accounts/youtube.json")).unwrap();
    go(&rig, HOUR + 1);
    assert_eq!(missed(&rig).await, "Účet nie je pripojený.");
}

/// That the login does not count is known only when it is used.
#[tokio::test]
async fn a_login_that_is_refused_is_a_failure_as_after_a_press() {
    let rig = Rig::new().await;
    rig.app.begin_plans();
    planned(&rig, HOUR).await;
    rig.fake.behave("youtube", Mode::TooMuch);
    go(&rig, HOUR + 1);
    until("it has failed", async || rig.post(YOUTUBE).await.state == State::Failed).await;
    assert!(rig.post(YOUTUBE).await.note.unwrap().contains("smie viac"));
    // It is not tried again by itself.
    rig.fake.behave("youtube", Mode::Good);
    a_while().await;
    assert_eq!((rig.post(YOUTUBE).await.attempt, rig.fake.published().len()), (1, 0));
}

#[tokio::test]
async fn what_cannot_be_pressed_cannot_be_planned() {
    let rig = Rig::new().await;
    for (at, words) in [(wall(-60), "už prešiel"), (wall(400 * 24 * HOUR), "na rok dopredu")] {
        let (status, told) = say(&rig, "plan", &wish(at)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(why(told).words().contains(words));
    }
    let mut other = wish(wall(HOUR));
    other["fingerprint"] = json!("x");
    assert_eq!(why(say(&rig, "plan", &other).await.1), api::Error::VideoChanged);
    let mut other = wish(wall(HOUR));
    other["seen"]["text"] = json!("Iný");
    assert_eq!(why(say(&rig, "plan", &other).await.1), api::Error::Changed);
    rig.press(YOUTUBE, &proposal()).await;
    rig.result(YOUTUBE).await;
    let told = why(say(&rig, "plan", &wish(wall(HOUR))).await.1);
    assert_eq!(told, refused(Refusal::AlreadyPublished));
    assert_eq!(rig.post(YOUTUBE).await.plan, None);

    let rig = Rig::with(Door::Open("Ja".into()), false).await;
    let told = why(say(&rig, "plan", &wish(wall(HOUR))).await.1);
    assert_eq!(told, api::Error::NotConnected);
}

#[tokio::test]
async fn a_service_that_is_published_by_hand_has_no_plan() {
    let first = Rig::new().await;
    let settings = Settings { is_facebook_on: false, ..first.settings.clone() };
    let copy = copy_of(first.folder.path());
    let rig = Rig::start(Door::Open("Ja".into()), first.fake.clone(), settings, copy).await;
    let mut body = wish(wall(HOUR));
    body["seen"]["title"] = json!("");
    let at = format!("/api/clips/{CLIP}/facebook/plan");
    assert_eq!(why(rig.ask(Method::POST, &at, &body).await.1), api::Error::NotConnected);
}

#[tokio::test]
async fn only_a_person_at_the_page_plans() {
    let rig = Rig::new().await;
    let body = wish(wall(HOUR));
    let at = format!("{}/api/clips/{CLIP}/youtube/plan", rig.base);
    for what in ["", "/move", "/cancel"] {
        let request = rig.http.post(format!("{at}{what}")).json(&body);
        let answer = request.header("Origin", "https://example.org").send().await.unwrap();
        assert_eq!(answer.status(), StatusCode::FORBIDDEN);
    }
    let request = rig.http.post(&at).header("Content-Type", "text/plain").body(body.to_string());
    assert_eq!(request.send().await.unwrap().status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

    // Nor does the socket of the notes.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = rig.app.clone().notes_router();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let socket = rig.http.post(format!("{base}/api/clips/{CLIP}/youtube/plan"));
    assert_eq!(socket.json(&body).send().await.unwrap().status(), StatusCode::NOT_FOUND);
    assert_eq!(plan(&rig).await, None);
}

/// The first round finds the database held by somebody else.
#[tokio::test]
async fn a_plan_that_could_not_be_looked_at_is_tried_again() {
    let rig = Rig::new().await;
    planned(&rig, HOUR).await;
    let db = rusqlite::Connection::open(rig.folder.path().join("data/content-creator.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER broken BEFORE INSERT ON audit WHEN NEW.what = 'plan: begun'
         BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;",
    )
    .unwrap();
    go(&rig, HOUR + 1);
    rig.app.begin_plans();
    a_while().await;
    // Neither half of it has happened.
    let post = rig.post(YOUTUBE).await;
    assert_eq!((post.state, post.attempt), (State::Draft, 0));
    assert_eq!(post.plan.unwrap().state, PlanState::Waiting);
    assert_eq!(rig.fake.published(), []);
    db.execute_batch("DROP TRIGGER broken").unwrap();
    until("it is out", async || rig.post(YOUTUBE).await.state == State::Published).await;
    assert_eq!(rig.fake.published().len(), 1);
}

#[tokio::test]
async fn the_open_pages_hear_of_a_plan() {
    let rig = Rig::new().await;
    let at = format!("{}/api/changes", rig.base.replace("http", "ws"));
    let (mut socket, _) = tokio_tungstenite::connect_async(at).await.unwrap();
    let mut heard = async || {
        let heard = tokio::time::timeout(Duration::from_secs(5), socket.next()).await;
        heard.expect("nothing").unwrap().unwrap().into_text().unwrap().to_string()
    };
    let number = planned(&rig, HOUR).await;
    assert_eq!(heard().await, CLIP);
    say(&rig, "plan/cancel", &json!({ "plan": number })).await;
    assert_eq!(heard().await, CLIP);
}

async fn send_note(rig: &Rig, key: &str) {
    let note = json!({ "key": key, "text": "Menšie titulky", "seconds": 1 });
    let sent = rig.ask(Method::POST, &format!("/api/clips/{CLIP}/notes"), &note).await;
    assert_eq!(sent.0, StatusCode::OK);
}

/// The address of the socket's router, for the working session.
async fn session(rig: &Rig) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = rig.app.clone().notes_router();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    base
}

async fn answer_note(rig: &Rig, id: i64) {
    let at = format!("{}/notes/{id}/answer", session(rig).await);
    let sent = rig.http.post(at).json(&json!({ "text": "Hotovo." })).send().await.unwrap();
    assert_eq!(sent.status(), StatusCode::OK);
}

async fn why_not(rig: &Rig) -> String {
    let plan = plan(rig).await.unwrap();
    assert_eq!(plan.state, PlanState::Waiting);
    plan.why.unwrap_or_default()
}

#[tokio::test]
async fn a_note_that_is_newer_than_the_plan_stops_it() {
    let rig = Rig::new().await;
    rig.app.begin_plans();
    planned(&rig, HOUR).await;
    assert_eq!(why_not(&rig).await, "");
    send_note(&rig, "key-0001").await;
    assert!(why_not(&rig).await.contains("pribudla pripomienka"));
    // Another time does not make the plan newer than the note.
    let number = plan(&rig).await.unwrap().number;
    let later = json!({ "plan": number, "at": wall(HOUR + 60), "seen_note": 1 });
    assert_eq!(say(&rig, "plan/move", &later).await.0, StatusCode::OK);
    assert!(why_not(&rig).await.contains("pribudla pripomienka"));
    go(&rig, HOUR + 61);
    assert!(missed(&rig).await.contains("pribudla pripomienka"));
}

#[tokio::test]
async fn when_the_note_is_answered_the_plan_counts_again() {
    let rig = Rig::new().await;
    rig.app.begin_plans();
    planned(&rig, HOUR).await;
    send_note(&rig, "key-0001").await;
    assert!(why_not(&rig).await.contains("pribudla pripomienka"));
    answer_note(&rig, 1).await;
    assert_eq!(why_not(&rig).await, "");
    go(&rig, HOUR + 1);
    until("it is out", async || rig.post(YOUTUBE).await.state == State::Published).await;
}

#[tokio::test]
async fn a_plan_that_is_newer_than_the_note_counts() {
    let rig = Rig::new().await;
    rig.app.begin_plans();
    send_note(&rig, "key-0001").await;
    let number = planned(&rig, HOUR).await;
    assert_eq!(why_not(&rig).await, "");
    send_note(&rig, "key-0002").await;
    assert!(why_not(&rig).await.contains("pribudla pripomienka"));
    say(&rig, "plan/cancel", &json!({ "plan": number })).await;
    planned(&rig, HOUR).await;
    go(&rig, HOUR + 1);
    until("it is out", async || rig.post(YOUTUBE).await.state == State::Published).await;
}

#[tokio::test]
async fn a_plan_of_what_was_changed_is_not_moved() {
    for (file, new, told) in [
        ("clip.mp4", "another video".to_owned(), "nové video"),
        ("clip.json", json!({ "title": "x", "texts": {} }).to_string(), "nový text"),
    ] {
        let rig = Rig::new().await;
        let number = planned(&rig, HOUR).await;
        std::fs::write(rig.folder.path().join("clips").join(CLIP).join(file), new).unwrap();
        let shift = json!({ "plan": number, "at": wall(2 * HOUR), "seen_note": 0 });
        let (status, refused) = say(&rig, "plan/move", &shift).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{file}");
        let words = why(refused).words();
        assert!(words.contains("už nič nevyjde") && words.contains(told), "{words}");
        assert_eq!(plan(&rig).await.unwrap().number, number);
        let cancel = say(&rig, "plan/cancel", &json!({ "plan": number })).await;
        assert_eq!(cancel.0, StatusCode::OK);
    }
}

/// Nobody publishes the plans here.
#[tokio::test]
async fn a_plan_does_not_promise_a_time_that_has_passed() {
    let rig = Rig::new().await;
    planned(&rig, HOUR).await;
    go(&rig, HOUR + 60);
    assert_eq!(why_not(&rig).await, "");
    go(&rig, HOUR + 180);
    assert!(why_not(&rig).await.contains("čas už prešiel"));
    go(&rig, 3 * HOUR + 180);
    assert!(why_not(&rig).await.contains("viac ako 2 hodiny"));
}

/// The next server has another setting for YouTube.
#[tokio::test]
async fn a_plan_goes_out_only_to_those_whom_the_person_was_shown() {
    let rig = Rig::new().await;
    let mut other = wish(wall(HOUR));
    other["visibility"] = json!("private");
    let (status, told) = say(&rig, "plan", &other).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{told}");
    planned(&rig, HOUR).await;
    let settings = Settings { youtube_privacy: "private".into(), ..rig.settings.clone() };
    let copy = copy_of(rig.folder.path());
    let next = Rig::start(Door::Open("Ja".into()), rig.fake.clone(), settings, copy).await;
    assert!(why_not(&next).await.contains("teraz je nastavené súkromné"));
    next.app.begin_plans();
    go(&next, HOUR + 1);
    assert!(missed(&next).await.contains("teraz je nastavené súkromné"));
}

#[tokio::test]
async fn a_file_that_cannot_be_read_now_is_tried_again() {
    for (file, told) in [("clip.mp4", "nedá prečítať"), ("clip.json", "poškodené")] {
        let rig = Rig::new().await;
        rig.app.begin_plans();
        planned(&rig, HOUR).await;
        let file = rig.folder.path().join("clips").join(CLIP).join(file);
        let whole = std::fs::read(&file).unwrap();
        // Somebody is just putting a new one there.
        std::fs::remove_file(&file).unwrap();
        go(&rig, HOUR + 1);
        a_while().await;
        assert!(why_not(&rig).await.contains(told));
        go(&rig, 2 * HOUR);
        a_while().await;
        assert!(why_not(&rig).await.contains(told));
        std::fs::write(&file, whole).unwrap();
        until("it is out", async || rig.post(YOUTUBE).await.state == State::Published).await;
        assert_eq!(rig.fake.published().len(), 1);
    }
}

#[tokio::test]
async fn a_file_that_cannot_be_read_for_two_hours_is_given_up() {
    let rig = Rig::new().await;
    rig.app.begin_plans();
    planned(&rig, HOUR).await;
    std::fs::remove_file(rig.folder.path().join("clips").join(CLIP).join("clip.mp4")).unwrap();
    go(&rig, 3 * HOUR + 1);
    let why = missed(&rig).await;
    assert!(why.contains("viac ako 2 hodiny") && why.contains("nedá prečítať"), "{why}");
}

/// It sleeps for an hour, unless it is woken.
#[tokio::test]
async fn a_new_plan_wakes_the_one_that_publishes() {
    let rig = Rig::sleepy().await;
    rig.app.begin_plans();
    a_while().await;
    planned(&rig, 2).await;
    until("it is out", async || rig.post(YOUTUBE).await.state == State::Published).await;
}

#[tokio::test]
async fn an_earlier_time_wakes_the_one_that_publishes() {
    let rig = Rig::sleepy().await;
    rig.app.begin_plans();
    let number = planned(&rig, 5 * HOUR).await;
    a_while().await;
    let earlier = json!({ "plan": number, "at": wall(2), "seen_note": 0 });
    assert_eq!(say(&rig, "plan/move", &earlier).await.0, StatusCode::OK);
    until("it is out", async || rig.post(YOUTUBE).await.state == State::Published).await;
}

/// So whoever answers a note knows that a clip waits for its time.
#[tokio::test]
async fn the_notes_tell_the_time_of_a_plan() {
    let rig = Rig::new().await;
    send_note(&rig, "key-0001").await;
    let at = format!("{}/notes", session(&rig).await);
    let told = async |path: &str| -> Value {
        let answer = rig.http.get(format!("{at}{path}")).send().await.unwrap();
        answer.json::<Value>().await.unwrap()[0]["plan"].clone()
    };
    assert_eq!(told("").await, json!(null));
    let number = planned(&rig, HOUR).await;
    for path in ["", "/wait"] {
        let utc: jiff::Timestamp = told(path).await.as_str().expect("no time").parse().unwrap();
        let left = utc.duration_since(now()).as_secs();
        assert!((HOUR - 10..=HOUR).contains(&left), "{left}");
    }
    say(&rig, "plan/cancel", &json!({ "plan": number })).await;
    assert_eq!(told("").await, json!(null));
}

/// What an old page sends: it was loaded before the note was written.
fn old_page(number: i64) -> [(&'static str, Value); 3] {
    let press = json!({ "seen": proposal(), "fingerprint": FINGERPRINT, "seen_note": 0 });
    let shift = json!({ "plan": number, "at": wall(2 * HOUR), "seen_note": 0 });
    [("publish", press), ("plan", wish(wall(HOUR))), ("plan/move", shift)]
}

#[tokio::test]
async fn a_note_that_the_person_has_not_seen_stops_every_way_out() {
    let rig = Rig::new().await;
    send_note(&rig, "key-0001").await;
    let [publish, make, _] = old_page(0);
    for (what, body) in [&publish, &make] {
        let (status, told) = say(&rig, what, body).await;
        assert_eq!((status, &told["what"]), (StatusCode::CONFLICT, &json!("unseennote")), "{what}");
    }
    let words = why(say(&rig, "plan", &make.1).await.1).words();
    assert_eq!(words, "Medzitým pribudla pripomienka. Prečítajte si ju a rozhodnite sa znova.");
    let post = rig.post(YOUTUBE).await;
    assert_eq!((post.state, post.attempt, post.plan), (State::Draft, 0, None));

    // A person who has seen it may plan; and one more note comes before the move.
    let number = planned(&rig, HOUR).await;
    send_note(&rig, "key-0002").await;
    let mut shift = json!({ "plan": number, "at": wall(2 * HOUR), "seen_note": 1 });
    let (status, told) = say(&rig, "plan/move", &shift).await;
    assert_eq!((status, &told["what"]), (StatusCode::CONFLICT, &json!("unseennote")));
    assert_eq!(plan(&rig).await.unwrap().number, number);
    // With the note before the eyes it can be moved, and is stopped still.
    shift["seen_note"] = json!(2);
    assert_eq!(say(&rig, "plan/move", &shift).await.0, StatusCode::OK);
    assert!(why_not(&rig).await.contains("pribudla pripomienka"));
    assert_eq!(rig.fake.published(), []);
}

#[tokio::test]
async fn a_page_that_says_nothing_about_notes_is_refused() {
    let rig = Rig::new().await;
    let number = planned(&rig, HOUR).await;
    let [publish, make, shift] = old_page(number);
    let refused = async |(what, mut body): (&str, Value)| {
        body.as_object_mut().unwrap().remove("seen_note");
        let answer = say(&rig, what, &body).await;
        assert_eq!(answer.0, StatusCode::UNPROCESSABLE_ENTITY, "{what}");
    };
    refused(shift).await;
    say(&rig, "plan/cancel", &json!({ "plan": number })).await;
    refused(publish).await;
    refused(make).await;
    assert_eq!(rig.post(YOUTUBE).await.attempt, 0);
}

/// An answered one asks for nothing any more.
#[tokio::test]
async fn an_answered_note_stops_nobody() {
    let rig = Rig::new().await;
    send_note(&rig, "key-0001").await;
    answer_note(&rig, 1).await;
    assert_eq!(rig.press(YOUTUBE, &proposal()).await.0, StatusCode::OK);
    assert_eq!(rig.result(YOUTUBE).await.state, State::Published);
}

/// A page cannot have seen a note that nobody has written yet.
#[tokio::test]
async fn a_note_of_the_future_is_not_seen() {
    let rig = Rig::new().await;
    let mut wish = wish(wall(HOUR));
    wish["seen_note"] = json!(1000);
    assert_eq!(say(&rig, "plan", &wish).await.0, StatusCode::OK);
    send_note(&rig, "key-0001").await;
    assert!(why_not(&rig).await.contains("pribudla pripomienka"));
}

/// Either the note was first, and nothing has begun, or the press was.
#[tokio::test]
async fn a_note_in_the_moment_of_the_press_is_before_or_after_it() {
    for _ in 0..20 {
        let rig = Rig::new().await;
        let text = proposal();
        let ((status, told), ()) =
            tokio::join!(rig.press(YOUTUBE, &text), send_note(&rig, "key-0001"));
        let post = rig.result(YOUTUBE).await;
        if status == StatusCode::OK {
            assert_eq!((post.state, post.attempt), (State::Published, 1));
        } else {
            assert_eq!(told["what"], "unseennote");
            assert_eq!((post.state, post.attempt), (State::Draft, 0));
            assert_eq!(rig.fake.published(), []);
        }
    }
}

#[tokio::test]
async fn a_plan_for_the_second_page_goes_out_with_the_text_of_the_first() {
    let rig = Rig::new().await;
    rig.app.begin_plans();
    let video = rig.folder.path().join("clips").join(CLIP).join("clip.mp4");
    std::fs::write(video, cc_fake::video(60, 1000)).unwrap();
    let clip = rig.ask(Method::GET, &format!("/api/clips/{CLIP}"), &json!(null)).await.1;
    let post = rig.post(Service::Facebook2).await;
    assert_eq!(post.text.text, proposal().text);
    let mut body = wish(wall(HOUR));
    body["seen"] = json!(post.text);
    body["fingerprint"] = clip["fingerprint"].clone();
    let at = format!("/api/clips/{CLIP}/facebook2/plan");
    let (status, told) = rig.ask(Method::POST, &at, &body).await;
    assert_eq!(status, StatusCode::OK, "{told}");
    go(&rig, HOUR + 60);
    let is_out = async || rig.post(Service::Facebook2).await.state == State::Published;
    until("the plan is out", is_out).await;
    let out = rig.fake.published();
    assert_eq!((out.len(), out[0].service, &out[0].text), (1, "facebook2", &proposal().text));
    assert_eq!(rig.post(Service::Facebook).await.state, State::Draft);
}
