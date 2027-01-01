//! The comments on the page, and the answers of a person.

use std::process::Stdio;
use std::time::Duration;

use cc_core::stats::Login;
use cc_core::talk::{Comments, Given, Replied, Talk};
use cc_core::{Service, State};
use cc_fake::Mode;
use cc_server::{Audit, Door};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::rig::{CLIP, Rig, copy_of, proposal};
use crate::statistics::{accounts, put_out};

const FIRST: &str = "Ug-one-video0";
const WORDS: &str = "Tajné slová odpovede";

async fn rig() -> Rig {
    let rig = Rig::new().await;
    put_out(&rig).await;
    cc_fake::connect_comments(&accounts(&rig)).unwrap();
    rig
}

async fn talk(rig: &Rig) -> Talk {
    let at = format!("{}/api/clips/{CLIP}/comments", rig.base);
    rig.http.get(at).send().await.unwrap().json().await.unwrap()
}

async fn given(rig: &Rig) -> Given {
    let Comments::Given(given) = talk(rig).await.comments else { panic!("no comments") };
    given
}

async fn send(rig: &Rig, key: &str, text: &str) -> (StatusCode, Value) {
    let path = format!("/api/clips/{CLIP}/comments/reply");
    rig.ask(Method::POST, &path, &json!({ "key": key, "comment": FIRST, "text": text })).await
}

async fn reply(rig: &Rig, key: &str) -> Replied {
    let (status, told) = send(rig, key, WORDS).await;
    assert_eq!(status, StatusCode::OK);
    serde_json::from_value(told).unwrap()
}

/// What the audit says about the answers.
fn audit(rig: &Rig) -> Vec<Audit> {
    let mut all = rig.app.audit(CLIP, Service::Youtube).unwrap();
    all.retain(|line| line.what.starts_with("reply"));
    all
}

#[tokio::test]
async fn a_person_answers_and_the_audit_knows_who_but_not_what() {
    let rig = rig().await;
    let told = talk(&rig).await;
    assert_eq!(told.reader.channel.as_deref(), Some("Skúšobný kanál"));
    assert_eq!(reply(&rig, "press-one").await, Replied::Sent);
    assert_eq!(rig.fake.replies().len(), 1);
    assert_eq!(rig.fake.replies()[0].text, WORDS);
    assert!(given(&rig).await.list[0].replies[0].is_ours);
    let lines = audit(&rig);
    let whats: Vec<_> = lines.iter().map(|line| &*line.what).collect();
    assert_eq!(whats, ["reply: pressed", "reply: sent"]);
    assert_eq!(lines[1].who, "Manažérka");
    assert_eq!(lines[1].answer.as_deref(), Some("to Ug-one-video0, as Ug-one-video0.new"));
    assert!(lines.iter().all(|line| line.text.text.is_empty()));
}

#[tokio::test]
async fn the_same_press_that_arrives_twice_sends_one_answer() {
    let rig = rig().await;
    rig.fake.behave("youtube-comments", Mode::Slow);
    // At the same moment, and once more when it is over.
    let (one, two) = tokio::join!(reply(&rig, "press-one"), reply(&rig, "press-one"));
    let mut came = [one, two];
    came.sort_by_key(|came| *came != Replied::Sent);
    assert_eq!(came, [Replied::Sent, Replied::Sending]);
    rig.fake.behave("youtube-comments", Mode::Good);
    assert_eq!(reply(&rig, "press-one").await, Replied::Sent);
    assert_eq!(rig.fake.replies().len(), 1);
    // Another press is another answer.
    assert_eq!(reply(&rig, "press-two").await, Replied::Sent);
    assert_eq!(rig.fake.replies().len(), 2);
}

#[tokio::test]
async fn an_unknown_result_is_told_and_nothing_is_sent_again() {
    let rig = rig().await;
    rig.fake.behave("youtube-comments", Mode::LostButTold);
    for _ in 0..3 {
        assert_eq!(reply(&rig, "press-one").await, Replied::Unknown);
    }
    assert_eq!(rig.fake.replies().len(), 1);
    assert_eq!(audit(&rig)[1].what, "reply: unknown");
    // One of ours is seen there, and it may be another one. Only a person can say which it is.
    rig.fake.behave("youtube-comments", Mode::Good);
    let first = given(&rig).await.list.remove(0);
    assert!(first.replies[0].is_ours && first.open.is_some());
}

#[tokio::test]
async fn an_answer_that_nobody_has_seen_is_shown_as_unclear() {
    let rig = rig().await;
    // A fault of the server at Google, before it has kept anything.
    rig.fake.behave("youtube-comments", Mode::Broken);
    assert_eq!(reply(&rig, "press-one").await, Replied::Unknown);
    rig.fake.behave("youtube-comments", Mode::Good);
    let given = given(&rig).await;
    assert!(given.list[0].open.is_some() && given.list[1].open.is_none());
}

const CHANNELS: &str = "GET /youtube-data/youtube/v3/channels";
const THREADS: &str = "GET /youtube-data/youtube/v3/commentThreads";
const INSERT: &str = "POST /youtube-data/youtube/v3/comments";

/// The page was told "unknown" while the answer was still waiting to go out.
#[tokio::test]
async fn an_answer_that_waits_too_long_before_it_goes_out_never_goes() {
    let rig = rig().await;
    for call in [CHANNELS, THREADS] {
        rig.fake.delay(call, Duration::from_secs(14));
    }
    let came = reply(&rig, "press-one").await;
    let Replied::Refused(why) = came else { panic!("{came:?}") };
    assert!(why.contains("ani neposlala"), "{why}");
    // Not later either, when nobody waits any more.
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert!(rig.fake.replies().is_empty());
    assert!(!rig.fake.calls().iter().any(|call| call == INSERT));
}

/// The server knows the end before the page stops waiting, and says it.
#[tokio::test]
async fn an_answer_whose_end_does_not_come_is_unknown_in_time() {
    let rig = rig().await;
    rig.fake.delay(INSERT, Duration::from_secs(40));
    let begun = std::time::Instant::now();
    assert_eq!(reply(&rig, "press-one").await, Replied::Unknown);
    assert!(begun.elapsed() < Duration::from_secs(35), "{:?}", begun.elapsed());
    assert_eq!(audit(&rig).last().unwrap().what, "reply: unknown");
}

/// The comments as the page gets them.
async fn threads(rig: &Rig) -> Value {
    let at = format!("{}/api/clips/{CLIP}/comments", rig.base);
    let told: Value = rig.http.get(at).send().await.unwrap().json().await.unwrap();
    told["comments"]["what"]["list"].clone()
}

async fn looked(rig: &Rig, key: &str, is_there: bool) -> StatusCode {
    let path = format!("/api/clips/{CLIP}/comments/looked");
    rig.ask(Method::POST, &path, &json!({ "key": key, "is_there": is_there })).await.0
}

/// Moves the press into the past, or with a number below zero into the future, as after a clock that
/// was set back.
fn make_older(rig: &Rig, seconds: i64) {
    let db = rusqlite::Connection::open(rig.folder.path().join("data/content-creator.db")).unwrap();
    let sql = "UPDATE replies SET at = strftime('%Y-%m-%dT%H:%M:%SZ', at, ? || ' seconds')";
    db.execute(sql, [(-seconds).to_string()]).unwrap();
}

/// YouTube may take the answer in after we have stopped waiting for its word.
#[tokio::test]
async fn that_an_answer_is_not_there_can_be_said_ten_minutes_after_the_press() {
    let rig = rig().await;
    rig.fake.behave("youtube-comments", Mode::Broken);
    assert_eq!(reply(&rig, "press-one").await, Replied::Unknown);
    rig.fake.behave("youtube-comments", Mode::Good);
    let is_early = async |rig: &Rig, wait: std::ops::RangeInclusive<u64>| {
        assert_eq!(looked(rig, "press-one", false).await, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(matches!(reply(rig, "press-two").await, Replied::Refused(_)));
        let told = threads(rig).await[0]["open"]["wait"].as_u64().unwrap();
        assert!(wait.contains(&told), "{told}");
    };
    is_early(&rig, 590..=600).await;
    make_older(&rig, 9 * 60);
    is_early(&rig, 50..=60).await;
    // A clock that was set back by an hour makes it longer and not shorter.
    make_older(&rig, -60 * 60);
    is_early(&rig, 3650..=3660).await;
    make_older(&rig, 60 * 60);
    // The next server counts from the same moment.
    let door = Door::Open("Manažérka".into());
    let copy = copy_of(rig.folder.path());
    let next = Rig::start(door, rig.fake.clone(), rig.settings.clone(), copy).await;
    next.app.begin().unwrap();
    is_early(&next, 50..=60).await;
    make_older(&next, 60);
    assert_eq!(threads(&next).await[0]["open"]["wait"], json!(0));
    assert_eq!(looked(&next, "press-one", false).await, StatusCode::OK);
    assert_eq!(reply(&next, "press-two").await, Replied::Sent);
    assert_eq!(rig.fake.replies().len(), 1);
}

#[tokio::test]
async fn that_an_answer_is_there_can_be_said_at_once() {
    let rig = rig().await;
    rig.fake.behave("youtube-comments", Mode::LostButTold);
    assert_eq!(reply(&rig, "press-one").await, Replied::Unknown);
    assert_eq!(looked(&rig, "press-one", true).await, StatusCode::OK);
}

#[tokio::test]
async fn after_an_unknown_end_nothing_goes_out_until_a_person_has_decided() {
    for is_there in [false, true] {
        let rig = rig().await;
        rig.fake.behave("youtube-comments", Mode::Broken);
        assert_eq!(reply(&rig, "press-one").await, Replied::Unknown);
        rig.fake.behave("youtube-comments", Mode::Good);
        let came = reply(&rig, "press-two").await;
        assert!(matches!(&came, Replied::Refused(why) if why.contains("Najprv")), "{came:?}");
        assert!(rig.fake.replies().is_empty());
        let open = threads(&rig).await[0]["open"].clone();
        assert_eq!((&open["key"], &open["is_sending"]), (&json!("press-one"), &json!(false)));

        make_older(&rig, 10 * 60);
        assert_eq!(looked(&rig, "press-one", is_there).await, StatusCode::OK);
        // Somebody else cannot say the opposite later.
        assert_eq!(looked(&rig, "press-one", !is_there).await, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(threads(&rig).await[0]["open"], Value::Null);
        let last = audit(&rig).pop().unwrap();
        let what = if is_there { "reply: is there" } else { "reply: is not there" };
        assert_eq!((&*last.what, &*last.who), (what, "Manažérka"));
        assert_eq!(reply(&rig, "press-two").await, Replied::Sent);
        assert_eq!(rig.fake.replies().len(), 1);
    }
}

/// Until the call is there.
async fn is_called(rig: &Rig, call: &str) {
    while !rig.fake.calls().iter().any(|made| made == call) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn while_an_answer_is_on_its_way_no_other_one_goes() {
    let rig = rig().await;
    rig.fake.delay(INSERT, Duration::from_secs(3));
    let meanwhile = async {
        is_called(&rig, INSERT).await;
        let came = reply(&rig, "press-two").await;
        assert!(matches!(&came, Replied::Refused(why) if why.contains("odosiela")), "{came:?}");
        assert_eq!(looked(&rig, "press-one", false).await, StatusCode::UNPROCESSABLE_ENTITY);
        // Whoever loads the page anew sees it, although it has just begun.
        let open = threads(&rig).await[0]["open"].clone();
        assert_eq!((&open["key"], &open["is_sending"]), (&json!("press-one"), &json!(true)));
        assert_eq!(send(&rig, "press-one", WORDS).await.1, json!({ "is": "sending" }));
    };
    let (came, ()) = tokio::join!(reply(&rig, "press-one"), meanwhile);
    assert_eq!(came, Replied::Sent);
    assert_eq!(rig.fake.replies().len(), 1);
    assert_eq!(threads(&rig).await[0]["open"], Value::Null);
}

#[tokio::test]
async fn of_two_presses_at_the_same_moment_one_goes() {
    let rig = rig().await;
    rig.fake.delay(INSERT, Duration::from_secs(1));
    let (one, two) = tokio::join!(reply(&rig, "press-one"), reply(&rig, "press-two"));
    let sent = [&one, &two].into_iter().filter(|came| **came == Replied::Sent).count();
    assert_eq!((sent, rig.fake.replies().len()), (1, 1), "{one:?} {two:?}");
}

#[tokio::test]
async fn an_answer_that_the_server_did_not_outlive_is_unknown_at_once() {
    let rig = rig().await;
    rig.fake.delay(INSERT, Duration::from_secs(2));
    let next = async {
        is_called(&rig, INSERT).await;
        let copy = copy_of(rig.folder.path());
        let door = Door::Open("Manažérka".into());
        let next = Rig::start(door, rig.fake.clone(), rig.settings.clone(), copy).await;
        next.app.begin().unwrap();
        let open = threads(&next).await[0]["open"].clone();
        assert_eq!((&open["key"], &open["is_sending"]), (&json!("press-one"), &json!(false)));
        assert_eq!(audit(&next).pop().unwrap().what, "reply: unknown");
        assert!(matches!(reply(&next, "press-two").await, Replied::Refused(_)));
    };
    tokio::join!(reply(&rig, "press-one"), next);
}

#[tokio::test]
async fn a_refusal_has_its_reason_and_another_press_may_go() {
    let rig = rig().await;
    for (mode, words) in
        [(Mode::Refuse, "odmietol"), (Mode::OtherChannel, "nie je pri našom videu")]
    {
        rig.fake.behave("youtube-comments", mode);
        let Replied::Refused(why) = reply(&rig, &format!("press-{mode:?}")).await else {
            panic!("{mode:?}")
        };
        assert!(why.contains(words), "{why}");
        assert_eq!(audit(&rig).last().unwrap().what, "reply: refused");
    }
    assert!(rig.fake.replies().is_empty());
    rig.fake.behave("youtube-comments", Mode::Good);
    assert_eq!(reply(&rig, "press-three").await, Replied::Sent);
}

#[tokio::test]
async fn what_is_empty_or_too_long_does_not_leave_the_server() {
    let rig = rig().await;
    let before = rig.fake.calls().len();
    for text in ["", " \n", &"a".repeat(10_001)] {
        let (status, _) = send(&rig, "press-one", text).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert_eq!(send(&rig, "short", "a").await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(rig.fake.calls().len(), before);
    assert!(audit(&rig).is_empty());
}

#[tokio::test]
async fn a_page_of_somebody_else_cannot_answer() {
    let rig = rig().await;
    let at = format!("{}/api/clips/{CLIP}/comments/reply", rig.base);
    let body = json!({ "key": "press-one", "comment": FIRST, "text": WORDS });
    let request = rig.http.post(&at).header("Origin", "https://other.example").json(&body);
    assert_eq!(request.send().await.unwrap().status(), StatusCode::FORBIDDEN);
    // What a form can send without asking first is not taken.
    let request = rig.http.post(&at).header("Content-Type", "text/plain").body(body.to_string());
    assert_eq!(request.send().await.unwrap().status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(rig.fake.replies().is_empty());
}

#[tokio::test]
async fn the_socket_of_the_notes_cannot_answer() {
    let rig = rig().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = rig.app.clone().notes_router();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let body = json!({ "key": "press-one", "comment": FIRST, "text": WORDS });
    let at = format!("{base}/api/clips/{CLIP}/comments/reply");
    let answer = rig.http.post(at).json(&body).send().await.unwrap();
    assert_eq!(answer.status(), StatusCode::NOT_FOUND);
}

/// The page may still be asking when a person takes back that the clip is out.
#[tokio::test]
async fn a_clip_that_is_not_out_has_no_comments_and_is_no_error() {
    let rig = Rig::new().await;
    assert_eq!(talk(&rig).await.comments, Comments::NoLink);
}

#[tokio::test]
async fn without_the_login_the_page_says_so() {
    let rig = Rig::new().await;
    put_out(&rig).await;
    cc_fake::give_client(&accounts(&rig)).unwrap();
    let told = talk(&rig).await;
    assert_eq!((told.comments, told.reader.login), (Comments::NotConnected, Login::None));
    assert!(told.reader.can_connect);
    assert!(matches!(reply(&rig, "press-one").await, Replied::Refused(_)));
    let at = format!("{}/api/clips/nie-je/comments", rig.base);
    assert_eq!(rig.http.get(at).send().await.unwrap().status(), StatusCode::NOT_FOUND);
}

/// The program itself, with a log of everything that it and its libraries can say.
#[tokio::test]
async fn no_comment_no_answer_and_no_token_reaches_the_log() {
    let rig = rig().await;
    cc_fake::connect_reading(&accounts(&rig)).unwrap();
    let at = rig.folder.path();
    // A copy of the data, because this server still holds its own.
    let data = at.join("data-of-the-program");
    std::fs::create_dir(&data).unwrap();
    for name in ["content-creator.db", "content-creator.db-wal"] {
        std::fs::copy(at.join("data").join(name), data.join(name)).unwrap();
    }
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let services = reqwest::Url::parse(&rig.settings.google_login).unwrap();
    let log = at.join("log");
    let file = std::fs::File::create(&log).unwrap();
    let mut program = tokio::process::Command::new(env!("CARGO_BIN_EXE_cc-server"))
        .env_clear()
        .env("RUST_LOG", "trace")
        .env("CC_PORT", port.to_string())
        .env("CC_LOCAL_DEV", "Manažérka")
        .env("CC_CLIPS", at.join("clips"))
        .env("CC_DATA", &data)
        .env("CC_PAGE", at.join("page"))
        .env("CC_ACCOUNTS", accounts(&rig))
        .env("CC_SERVICES_AT", services.origin().ascii_serialization())
        .stdout(Stdio::from(file.try_clone().unwrap()))
        .stderr(Stdio::from(file))
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}/api/clips/{CLIP}");
    for _ in 0..200 {
        if rig.http.get(&base).send().await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for (number, mode) in
        [Mode::Good, Mode::Refuse, Mode::ErrorButOut, Mode::LoggedOut].into_iter().enumerate()
    {
        rig.fake.behave("youtube-comments", mode);
        rig.fake.behave("youtube-read", mode);
        for what in ["statistics", "comments"] {
            let answer = rig.http.get(format!("{base}/{what}")).send().await.unwrap();
            assert_eq!(answer.status(), StatusCode::OK);
        }
        let body = json!({ "key": format!("press-no-{number}"), "comment": FIRST, "text": WORDS });
        let sent = rig.http.post(format!("{base}/comments/reply")).json(&body).send().await;
        assert_eq!(sent.unwrap().status(), StatusCode::OK);
    }
    program.kill().await.unwrap();
    let log = std::fs::read_to_string(log).unwrap();
    assert!(log.contains("reply: sent") && log.contains("reply: unknown"), "{log}");
    for secret in
        ["Tajné", "Toto mi pomohlo", "divak", "fake-access", "fake-refresh", "fake-app-word"]
    {
        assert!(!log.contains(secret), "{secret} is in the log");
    }
}

/// "It was a mistake" at a clip whose folder is gone, while the page was asking for the comments.
#[tokio::test]
async fn a_clip_without_its_folder_that_is_not_out_any_more_has_no_comments() {
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Lost);
    rig.press(Service::Youtube, &proposal()).await;
    assert_eq!(rig.result(Service::Youtube).await.state, State::Unknown);
    std::fs::remove_dir_all(rig.folder.path().join("clips").join(CLIP)).unwrap();
    assert_eq!(talk(&rig).await.comments, Comments::NoLink);
    let nowhere = format!("{}/api/clips/nikde/comments", rig.base);
    assert_eq!(rig.http.get(nowhere).send().await.unwrap().status(), StatusCode::NOT_FOUND);
}
