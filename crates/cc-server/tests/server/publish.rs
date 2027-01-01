use std::time::Duration;

use cc_core::api::Connection;
use cc_core::{Refusal, Service, State, Text, api};
use cc_fake::Mode;
use cc_publish::Settings;
use cc_server::Door;
use futures_util::StreamExt as _;
use reqwest::{Method, StatusCode};
use serde_json::json;

use crate::rig::{CLIP, FINGERPRINT, Rig, VIDEO, copy_of, proposal, put_clip};

fn of(service: Service) -> Text {
    if service.has_title() { proposal() } else { Text { title: String::new(), ..proposal() } }
}

fn why(told: serde_json::Value) -> api::Error {
    serde_json::from_value(told).unwrap()
}

#[tokio::test]
async fn a_press_publishes_and_is_written_down() {
    let rig = Rig::new().await;
    // Facebook wants to know how long the video is, and this one has no length.
    for service in [Service::Instagram, Service::Youtube, Service::Tiktok] {
        assert_eq!(rig.press(service, &of(service)).await.0, StatusCode::OK);
        assert_eq!(rig.result(service).await.state, State::Published);
        let audit = rig.app.audit(CLIP, service).unwrap();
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

    assert_eq!(say(&rig, Service::Youtube, true).await.0, StatusCode::OK);
    assert_eq!(rig.post(Service::Youtube).await.state, State::Published);
    let again = say(&rig, Service::Youtube, false).await;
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
        assert_eq!(rig.post(service).await.connection, Connection::None);
        assert_eq!(why(rig.press(service, &of(service)).await.1), api::Error::NotConnected);
        assert_eq!(rig.post(service).await.state, State::Draft);
    }
}

#[tokio::test]
async fn another_video_than_the_one_that_was_watched_does_not_go_out() {
    let rig = Rig::new().await;
    let clip = rig.folder.path().join("clips").join(CLIP);
    std::fs::write(clip.join("new"), "another video").unwrap();
    std::fs::rename(clip.join("new"), clip.join("clip.mp4")).unwrap();
    let (status, told) = rig.press(Service::Youtube, &proposal()).await;
    assert_eq!((status, why(told)), (StatusCode::CONFLICT, api::Error::VideoChanged));
    assert_eq!(rig.post(Service::Youtube).await.state, State::Draft);
    assert_eq!(rig.fake.published(), []);
}

#[tokio::test]
async fn what_is_uploaded_is_the_file_that_was_checked() {
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Slow);
    rig.press(Service::Youtube, &proposal()).await;
    // While it is on its way, somebody puts another one in its place.
    let clip = rig.folder.path().join("clips").join(CLIP);
    std::fs::write(clip.join("new"), "another video").unwrap();
    std::fs::rename(clip.join("new"), clip.join("clip.mp4")).unwrap();
    rig.result(Service::Youtube).await;
    let out = rig.fake.published();
    assert_eq!(out.iter().map(|p| &*p.bytes).collect::<Vec<_>>(), [VIDEO]);
}

#[tokio::test]
async fn the_next_server_asks_for_what_was_on_its_way() {
    let rig = Rig::new().await;
    rig.fake.behave("instagram", Mode::Lost);
    rig.press(Service::Instagram, &of(Service::Instagram)).await;
    assert_eq!(rig.result(Service::Instagram).await.state, State::Unknown);
    let early = say(&rig, Service::Instagram, false).await;
    assert_eq!(
        (early.0, why(early.1)),
        (StatusCode::CONFLICT, api::Error::State(Refusal::TooEarly))
    );
    assert!(rig.post(Service::Instagram).await.wait > 1700);

    // The same folder with a new server; by now Instagram knows.
    let Rig { fake, settings, folder, .. } = rig;
    let copy = copy_of(folder.path());
    fake.behave("instagram", Mode::Good);
    let next = Rig::start(Door::Open("Ja".into()), fake, settings, copy).await;
    next.app.begin().unwrap();
    for _ in 0..200 {
        if next.post(Service::Instagram).await.state == State::Published {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(next.post(Service::Instagram).await.state, State::Published);
    assert_eq!(next.fake.published().len(), 1);
}

fn looked(service: &str) -> String {
    format!("/api/clips/{CLIP}/{service}/looked")
}

#[tokio::test]
async fn it_is_there_can_be_taken_back() {
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Lost);
    rig.press(Service::Youtube, &proposal()).await;
    rig.result(Service::Youtube).await;
    say(&rig, Service::Youtube, true).await;
    assert!(rig.post(Service::Youtube).await.by_hand);
    let back = format!("/api/clips/{CLIP}/youtube/take-back");
    assert_eq!(rig.ask(Method::POST, &back, &json!({ "attempt": 1 })).await.0, StatusCode::OK);
    assert_eq!(rig.post(Service::Youtube).await.state, State::Unknown);
    assert_eq!(
        rig.ask(Method::POST, &back, &json!({ "attempt": 1 })).await.0,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn an_account_that_may_do_more_is_refused_at_the_start() {
    let rig = Rig::new().await;
    rig.fake.behave("tiktok", Mode::TooMuch);
    rig.app.begin().unwrap();
    for _ in 0..200 {
        if rig.post(Service::Tiktok).await.connection != Connection::Ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(matches!(rig.post(Service::Tiktok).await.connection, Connection::Refused(_)));
    let (status, _) = rig.press(Service::Tiktok, &of(Service::Tiktok)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(rig.post(Service::Tiktok).await.state, State::Draft);
    assert_eq!(rig.fake.published(), []);
}

#[tokio::test]
async fn facebook_is_done_by_hand_until_it_is_switched_on() {
    let Rig { fake, settings, folder, .. } = Rig::new().await;
    let settings = Settings { is_facebook_on: false, ..settings };
    let data = folder.path().join("data");
    std::fs::rename(&data, folder.path().join("old")).unwrap();
    let rig = Rig::start(Door::Open("Ja".into()), fake, settings, folder).await;
    assert_eq!(rig.post(Service::Facebook).await.connection, Connection::ByHand);
    let (_, told) = rig.press(Service::Facebook, &of(Service::Facebook)).await;
    assert_eq!(why(told), api::Error::NotConnected);
    assert_eq!(rig.fake.calls(), Vec::<String>::new());
}

#[tokio::test]
async fn youtube_is_connected_by_a_command() {
    let rig = Rig::new().await;
    let accounts = rig.folder.path().join("accounts");
    std::fs::remove_file(accounts.join("youtube.json")).unwrap();
    cc_fake::give_client(&accounts).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let here = format!("http://{}/", listener.local_addr().unwrap());
    let (say, mut said) = tokio::sync::mpsc::unbounded_channel();
    let settings = rig.settings.clone();
    let connecting = tokio::spawn(async move {
        let say = |address: &str| say.send(address.to_owned()).unwrap();
        cc_server::connect_youtube(&accounts, settings, listener, None, say).await
    });
    let address = said.recv().await.unwrap();
    // Somebody who guesses is sent away, and the command goes on waiting.
    let guess = rig.http.get(format!("{here}?state=x&code=fake-code")).send().await.unwrap();
    assert_eq!(guess.status(), StatusCode::BAD_REQUEST);
    // The browser goes to Google and comes back by itself.
    let answer = rig.http.get(address).send().await.unwrap();
    assert_eq!(answer.status(), StatusCode::OK);
    assert!(answer.text().await.unwrap().contains("je pripojený"));
    connecting.await.unwrap().unwrap();
    assert_eq!(rig.post(Service::Youtube).await.connection, Connection::Ready);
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

/// A rig in which somebody can say at once that a video is not there.
async fn impatient() -> Rig {
    let Rig { fake, settings, folder, .. } = Rig::new().await;
    std::fs::rename(folder.path().join("data"), folder.path().join("old")).unwrap();
    Rig::waiting(Door::Open("Ja".into()), fake, settings, folder, Duration::ZERO).await
}

/// The login is taken away while a result is unknown: the clip must not go out a second time.
#[tokio::test]
async fn review_twice() {
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Lost);
    rig.press(Service::Youtube, &proposal()).await;
    assert_eq!(rig.result(Service::Youtube).await.state, State::Unknown);
    let login = rig.folder.path().join("accounts/youtube.json");
    let kept = std::fs::read(&login).unwrap();
    std::fs::remove_file(&login).unwrap();
    // What a restart does.
    rig.app.begin().unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(rig.post(Service::Youtube).await.state, State::Unknown);
    std::fs::write(&login, kept).unwrap();
    rig.fake.behave("youtube", Mode::Good);
    rig.press(Service::Youtube, &proposal()).await;
    rig.result(Service::Youtube).await;
    assert_eq!(rig.fake.published().len(), 1);
}

/// While the service is busy with another clip it cannot be asked, and nobody may go on without.
#[tokio::test]
async fn review_not_there_is_not_taken_without_asking() {
    let rig = impatient().await;
    rig.fake.behave("youtube", Mode::Lost);
    rig.press(Service::Youtube, &proposal()).await;
    assert_eq!(rig.result(Service::Youtube).await.state, State::Unknown);
    put_clip(rig.folder.path(), "druhy-klip");
    rig.fake.behave("youtube", Mode::Slow);
    let press = json!({ "seen": proposal(), "fingerprint": FINGERPRINT, "seen_note": 0 });
    rig.ask(Method::POST, "/api/clips/druhy-klip/youtube/publish", &press).await;
    // The other clip takes some seconds; then the service is asked, and it knows.
    let no = answer(&rig, Service::Youtube, false).await;
    rig.ask(Method::POST, &looked("youtube"), &no).await;
    until("the result", async || rig.post(Service::Youtube).await.state == State::Published).await;
    let what: Vec<_> =
        rig.app.audit(CLIP, Service::Youtube).unwrap().into_iter().map(|a| a.what).collect();
    assert_eq!(what, ["pressed", "unknown", "published"]);
}

/// The database refuses the result for a while.
#[tokio::test]
async fn review_a_result_is_written_as_soon_as_it_can_be() {
    let rig = Rig::new().await;
    let db = rusqlite::Connection::open(rig.folder.path().join("data/content-creator.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER broken BEFORE INSERT ON audit WHEN NEW.who = 'server'
         BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;",
    )
    .unwrap();
    rig.press(Service::Youtube, &proposal()).await;
    until("it is out", async || rig.fake.published().len() == 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(rig.post(Service::Youtube).await.state, State::Publishing);
    db.execute_batch("DROP TRIGGER broken").unwrap();
    until("the result", async || rig.post(Service::Youtube).await.state == State::Published).await;
}

/// Somebody has tidied up the folder before the result was known.
#[tokio::test]
async fn review_a_clip_without_its_folder_can_be_settled() {
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Lost);
    rig.press(Service::Youtube, &proposal()).await;
    assert_eq!(rig.result(Service::Youtube).await.state, State::Unknown);
    std::fs::remove_dir_all(rig.folder.path().join("clips").join(CLIP)).unwrap();
    let clips = async || rig.ask(Method::GET, "/api/clips", &json!(null)).await.1["clips"].clone();
    let shown = clips().await;
    assert_eq!(
        (&shown[0]["slug"], &shown[0]["posts"][0]["state"]),
        (&json!(CLIP), &json!("unknown"))
    );
    assert_eq!(shown[0]["posts"].as_array().unwrap().len(), 1);
    let there = say(&rig, Service::Youtube, true).await;
    assert_eq!(there.0, StatusCode::OK);
    // A mistake can be taken back here too.
    let shown = clips().await;
    assert_eq!(shown[0]["posts"][0]["by_hand"], json!(true));
    let body = json!({ "attempt": shown[0]["posts"][0]["attempt"] });
    let back = rig.ask(Method::POST, &format!("/api/clips/{CLIP}/youtube/take-back"), &body).await;
    assert_eq!(back.0, StatusCode::OK);
    assert_eq!(clips().await[0]["posts"][0]["state"], json!("unknown"));
}

fn db(rig: &Rig) -> rusqlite::Connection {
    rusqlite::Connection::open(rig.folder.path().join("data/content-creator.db")).unwrap()
}

fn put_unknown(rig: &Rig, clip: &str, service: &str, place: &str) {
    db(rig)
        .execute(
            "INSERT INTO posts (clip, service, state, title, text, place, since)
             VALUES (?, ?, 'unknown', 'Názov', 'Návrh #viera', ?, 0)",
            rusqlite::params![clip, service, place],
        )
        .unwrap();
}

/// What the page sends when somebody presses "Video tam je" or "Video tam nie je": with what it
/// was shown.
async fn answer(rig: &Rig, service: Service, is_there: bool) -> serde_json::Value {
    let clip = rig.ask(Method::GET, &format!("/api/clips/{CLIP}"), &json!(null)).await.1;
    let posts = clip["posts"].as_array().unwrap();
    let post = posts.iter().find(|post| post["service"] == service.key()).unwrap();
    json!({ "is_there": is_there, "attempt": post["attempt"], "is_silent": post["is_silent"] })
}

async fn say(rig: &Rig, service: Service, is_there: bool) -> (StatusCode, serde_json::Value) {
    let body = answer(rig, service, is_there).await;
    rig.ask(Method::POST, &looked(service.key()), &body).await
}

/// After a restart an old upload is asked for, and meanwhile somebody publishes anew.
#[tokio::test]
async fn t3_stale_place() {
    let Rig { fake, settings, folder, .. } = Rig::new().await;
    std::fs::rename(folder.path().join("data"), folder.path().join("old")).unwrap();
    let settings = Settings { wait: Some(Duration::from_millis(300)), ..settings };
    let rig = Rig::start(Door::Open("Ja".into()), fake, settings, folder).await;
    // An old upload that never got a byte.
    let accounts = rig.folder.path().join("accounts");
    let services = cc_publish::Services::new(Some(accounts), rig.settings.clone()).unwrap();
    let video = rig.folder.path().join("clips").join(CLIP).join("clip.mp4");
    let video = cc_publish::Videos::default().open(&video).unwrap();
    let place = std::sync::Mutex::new(String::new());
    let keep = |new: &str| {
        *place.lock().unwrap() = new.into();
        Err("no".into())
    };
    services.publish(Service::Youtube, &video, &proposal(), &keep).await.unwrap_err();
    let place = place.lock().unwrap().clone();
    put_clip(rig.folder.path(), "iny-klip");
    // This one is asked first and takes a while.
    put_unknown(&rig, "iny-klip", "instagram", "999");
    put_unknown(&rig, CLIP, "youtube", &place);
    rig.app.begin().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    // YouTube has nothing of it and does not know more, so the person decides.
    assert_eq!(say(&rig, Service::Youtube, false).await.0, StatusCode::OK);
    rig.fake.behave("youtube", Mode::Lost);
    assert_eq!(rig.press(Service::Youtube, &proposal()).await.0, StatusCode::OK);
    for _ in 0..2000 {
        if rig.post(Service::Youtube).await.state == State::Unknown {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(rig.fake.published().len(), 1);
    rig.fake.behave("youtube", Mode::Good);
    tokio::time::sleep(Duration::from_secs(6)).await;
    // What the old upload says is not about this one.
    assert_eq!(rig.post(Service::Youtube).await.state, State::Unknown);
    rig.press(Service::Youtube, &proposal()).await;
    rig.result(Service::Youtube).await;
    assert_eq!(rig.fake.published().len(), 1);
}

/// A page that was left open for a day.
#[tokio::test]
async fn an_old_tab_says_nothing_about_a_newer_attempt() {
    let rig = impatient().await;
    rig.fake.behave("instagram", Mode::Lost);
    let press = async || {
        rig.press(Service::Instagram, &of(Service::Instagram)).await;
        assert_eq!(rig.result(Service::Instagram).await.state, State::Unknown);
    };
    press().await;
    let [yes, no] = [true, false].map(|is_there| answer(&rig, Service::Instagram, is_there));
    let (yes, no) = (yes.await, no.await);
    let send = async |body| rig.ask(Method::POST, &looked("instagram"), body).await;
    assert_eq!(send(&no).await.0, StatusCode::OK);
    press().await;
    for old in [&yes, &no] {
        let (status, told) = send(old).await;
        assert_eq!((status, &told["what"]), (StatusCode::CONFLICT, &json!("oldattempt")));
    }
    assert_eq!(rig.post(Service::Instagram).await.state, State::Unknown);
    let yes = answer(&rig, Service::Instagram, true).await;
    assert_eq!(send(&yes).await.0, StatusCode::OK);
}

/// "It is out" comes while the database cannot be written.
#[tokio::test]
async fn t3_settle_fails() {
    let rig = impatient().await;
    rig.fake.behave("youtube", Mode::Lost);
    rig.press(Service::Youtube, &proposal()).await;
    assert_eq!(rig.result(Service::Youtube).await.state, State::Unknown);
    rig.fake.behave("youtube", Mode::Good);
    let no = answer(&rig, Service::Youtube, false).await;
    let other = db(&rig);
    let held = std::thread::spawn(move || {
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        std::thread::sleep(Duration::from_secs(7));
        other.execute_batch("ROLLBACK").unwrap();
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    rig.ask(Method::POST, &looked("youtube"), &no).await;
    held.join().unwrap();
    until("the result", async || rig.post(Service::Youtube).await.state == State::Published).await;
    rig.press(Service::Youtube, &proposal()).await;
    rig.result(Service::Youtube).await;
    assert_eq!(rig.fake.published().len(), 1);
}

/// The service takes the question and never says a word.
#[tokio::test]
async fn t3_hanging_service() {
    let rig = impatient().await;
    let quiet = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let place = format!("10 http://{}/s", quiet.local_addr().unwrap());
    put_unknown(&rig, CLIP, "youtube", &place);
    // First the person is told that the service does not answer, and only then decides.
    let no = answer(&rig, Service::Youtube, false).await;
    let (status, told) = rig.ask(Method::POST, &looked("youtube"), &no).await;
    assert_eq!((status, &told["why"]), (StatusCode::CONFLICT, &json!("silent")));
    assert_eq!(rig.post(Service::Youtube).await.state, State::Unknown);
    let no = answer(&rig, Service::Youtube, false).await;
    assert_eq!(no["is_silent"], json!(true));
    assert_eq!(rig.ask(Method::POST, &looked("youtube"), &no).await.0, StatusCode::OK);
    assert_eq!(rig.post(Service::Youtube).await.state, State::Draft);
}

/// The service takes twelve seconds. The person does not wait so long, and the answer still counts.
#[tokio::test]
async fn a_question_goes_on_while_nobody_waits() {
    let rig = Rig::new().await;
    let slow = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let place = format!("10 http://{}/s", slow.local_addr().unwrap());
    put_unknown(&rig, CLIP, "youtube", &place);
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let (mut socket, _) = slow.accept().await.unwrap();
        assert!(socket.read(&mut [0; 4096]).await.unwrap() > 0);
        tokio::time::sleep(Duration::from_secs(12)).await;
        let body = r#"{"id":"abc","status":{"uploadStatus":"uploaded","privacyStatus":"public"}}"#;
        let head = format!("HTTP/1.1 201 Created\r\ncontent-length: {}\r\n\r\n", body.len());
        socket.write_all(format!("{head}{body}").as_bytes()).await.unwrap();
    });
    let (status, told) = say(&rig, Service::Youtube, false).await;
    assert_eq!((status, &told["why"]), (StatusCode::CONFLICT, &json!("busy")));
    assert!(!rig.post(Service::Youtube).await.is_silent, "ten minutes are not over");
    until("the answer", async || rig.post(Service::Youtube).await.state == State::Published).await;
}

/// A service that takes `first` for its first answer and is quick after that.
async fn slow_service(rig: &Rig, first: Duration, answer: &'static str) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let slow = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    put_unknown(rig, CLIP, "youtube", &format!("10 http://{}/s", slow.local_addr().unwrap()));
    tokio::spawn(async move {
        let mut pause = first;
        loop {
            let (mut socket, _) = slow.accept().await.unwrap();
            assert!(socket.read(&mut [0; 4096]).await.unwrap() > 0);
            tokio::time::sleep(pause).await;
            pause = Duration::ZERO;
            let _ = socket.write_all(answer.as_bytes()).await;
        }
    });
}

/// It does not know, and says so only when nobody waits any more.
#[tokio::test]
async fn r4_slow_but_answers() {
    let rig = Rig::new().await;
    let unknown = "HTTP/1.1 308 Resume\r\nconnection: close\r\ncontent-length: 0\r\n\r\n";
    slow_service(&rig, Duration::from_secs(12), unknown).await;
    let (status, told) = say(&rig, Service::Youtube, false).await;
    assert_eq!((status, &told["why"]), (StatusCode::CONFLICT, &json!("busy")));
    // The page hears that the answer is there.
    let at = format!("{}/api/changes", rig.base.replace("http", "ws"));
    let (mut socket, _) = tokio_tungstenite::connect_async(at).await.unwrap();
    let heard = tokio::time::timeout(Duration::from_secs(8), socket.next()).await;
    assert_eq!(heard.expect("nothing").unwrap().unwrap().into_text().unwrap(), CLIP);
    assert_eq!(say(&rig, Service::Youtube, false).await.0, StatusCode::OK);
    assert_eq!(rig.post(Service::Youtube).await.state, State::Draft);
}

/// The answer comes when somebody has just said "it is there", and that was a mistake.
#[tokio::test]
async fn an_answer_that_came_too_late_is_asked_for_anew() {
    let rig = Rig::new().await;
    let out =
        "HTTP/1.1 201 Created\r\nconnection: close\r\ncontent-length: 12\r\n\r\n{\"id\":\"abc\"}";
    slow_service(&rig, Duration::from_secs(3), out).await;
    let no = async { say(&rig, Service::Youtube, false).await };
    let meanwhile = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(say(&rig, Service::Youtube, true).await.0, StatusCode::OK);
    };
    tokio::join!(no, meanwhile);
    assert!(rig.post(Service::Youtube).await.by_hand);
    let back = format!("/api/clips/{CLIP}/youtube/take-back");
    let back = rig.ask(Method::POST, &back, &json!({ "attempt": 0 })).await;
    assert_eq!(back.0, StatusCode::OK);
    say(&rig, Service::Youtube, false).await;
    let post = rig.post(Service::Youtube).await;
    assert_eq!((post.state, post.by_hand), (State::Published, false));
}

#[tokio::test]
async fn what_is_out_by_another_way_does_not_go_out_again() {
    let rig = Rig::new().await;
    let tiktok = Service::Tiktok;
    let at = format!("/api/clips/{CLIP}/tiktok");
    let say = async |what: &str| {
        rig.ask(Method::POST, &format!("{at}/{what}"), &json!({ "attempt": 0 })).await.0
    };
    assert_eq!(say("already").await, StatusCode::OK);
    let post = rig.post(tiktok).await;
    assert_eq!((post.state, post.by_hand, post.text), (State::Published, true, of(tiktok)));
    let (_, told) = rig.press(tiktok, &of(tiktok)).await;
    assert_eq!(why(told), api::Error::State(Refusal::AlreadyPublished));
    assert_eq!(say("already").await, StatusCode::CONFLICT);
    assert_eq!(rig.fake.calls(), Vec::<String>::new());

    // A mistake: it is looked at once more, and then it can go out.
    assert_eq!(say("take-back").await, StatusCode::OK);
    let not_there = json!({ "is_there": false, "attempt": 0 });
    let (status, _) = rig.ask(Method::POST, &format!("{at}/looked"), &not_there).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rig.press(tiktok, &of(tiktok)).await.0, StatusCode::OK);
    assert_eq!(rig.result(tiktok).await.state, State::Published);
    assert_eq!(rig.fake.published().len(), 1);
    // What went out from here is not said by a person.
    let old = rig.ask(Method::POST, &format!("{at}/already"), &json!({ "attempt": 1 })).await.0;
    assert_eq!(old, StatusCode::CONFLICT);
    assert!(!rig.post(tiktok).await.by_hand);
}

#[tokio::test]
async fn what_is_on_tiktok_by_another_way_is_told_without_our_own() {
    let rig = Rig::new().await;
    let at = format!("/api/clips/{CLIP}/tiktok/others");
    let others = async || rig.ask(Method::GET, &at, &json!(null)).await;
    assert_eq!(others().await, (StatusCode::OK, json!([])));
    rig.fake.behave("tiktok", Mode::ByHand);
    rig.press(Service::Tiktok, &of(Service::Tiktok)).await;
    assert!(rig.result(Service::Tiktok).await.link.is_some());
    // Ours is on the list of TikTok too, and the page knows it.
    let (status, told) = others().await;
    assert_eq!(status, StatusCode::OK);
    let all: Vec<api::Other> = serde_json::from_value(told).unwrap();
    let links: Vec<_> = all.iter().map(|one| &*one.link).collect();
    assert_eq!(links, ["https://www.tiktok.com/@ucet/video/by-hand"]);
    assert_eq!(all[0].at, "2026-12-29T09:12:27".parse().ok());

    rig.fake.behave("tiktok", Mode::Broken);
    assert_eq!(others().await.0, StatusCode::INTERNAL_SERVER_ERROR);
    // Nothing is read of a service where the owner has not allowed it.
    let youtube = format!("/api/clips/{CLIP}/youtube/others");
    assert_eq!(rig.ask(Method::GET, &youtube, &json!(null)).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn one_without_an_address_hides_no_other() {
    let rig = Rig::new().await;
    rig.fake.behave("tiktok", Mode::ManyByHand);
    let at = format!("/api/clips/{CLIP}/tiktok/others");
    let (status, told) = rig.ask(Method::GET, &at, &json!(null)).await;
    assert_eq!(status, StatusCode::OK);
    let all: Vec<api::Other> = serde_json::from_value(told).unwrap();
    // Not the whole account, but more than a few.
    assert_eq!(all.len(), 10);
    assert_eq!((&*all[0].text, &*all[0].link), ("Staršie", ""));
    assert_eq!(all[1].link, "https://www.tiktok.com/@ucet/video/older-1");
}

/// Such as a page that was opened before there was a question.
#[tokio::test]
async fn nothing_goes_to_tiktok_unless_the_person_was_asked() {
    let rig = Rig::new().await;
    let at = |what: &str| format!("/api/clips/{CLIP}/tiktok/{what}");
    let mut press = json!({ "seen": of(Service::Tiktok), "fingerprint": FINGERPRINT,
        "seen_note": 0 });
    let mut plan = press.clone();
    plan["at"] = json!("2027-01-16T19:00:00");
    plan["visibility"] = json!("public");
    for silence in [json!(null), json!(false)] {
        if silence == json!(false) {
            press["knows_others"] = silence.clone();
            plan["knows_others"] = silence;
        }
        assert_ne!(rig.ask(Method::POST, &at("publish"), &press).await.0, StatusCode::OK);
        assert_ne!(rig.ask(Method::POST, &at("plan"), &plan).await.0, StatusCode::OK);
    }
    assert_eq!(rig.post(Service::Tiktok).await.state, State::Draft);
    assert!(rig.fake.published().is_empty());
    plan["knows_others"] = json!(true);
    assert_eq!(rig.ask(Method::POST, &at("plan"), &plan).await.0, StatusCode::OK);
    // Of the others nobody is asked.
    let path = format!("/api/clips/{CLIP}/instagram/publish");
    assert_eq!(rig.ask(Method::POST, &path, &press).await.0, StatusCode::OK);
}

/// A press for TikTok that it still works on when we have stopped waiting.
async fn worked_on() -> Rig {
    let Rig { fake, settings, folder, .. } = Rig::new().await;
    std::fs::rename(folder.path().join("data"), folder.path().join("old")).unwrap();
    let door = Door::Open("Ja".into());
    let rig = Rig::waiting(door, fake, settings, folder, Duration::ZERO).await;
    rig.fake.behave("tiktok", Mode::ErrorAndLost);
    rig.press(Service::Tiktok, &of(Service::Tiktok)).await;
    assert_eq!(rig.result(Service::Tiktok).await.state, State::Unknown);
    rig
}

/// TikTok has once worked for 72 minutes on a video (1.1.2027).
#[tokio::test]
async fn a_video_that_tiktok_still_works_on_is_asked_for_until_it_is_out() {
    let (rig, tiktok) = (worked_on().await, Service::Tiktok);
    // Nobody can say that it is not there as long as TikTok says that it works on it.
    let (status, _) = say(&rig, tiktok, false).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let post = rig.post(tiktok).await;
    assert_eq!((post.state, post.is_working, post.does_not_know), (State::Unknown, true, false));

    rig.app.begin_asking(Duration::from_millis(20));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(rig.post(tiktok).await.state, State::Unknown);
    rig.fake.behave("tiktok", Mode::Good);
    let post = loop {
        let post = rig.post(tiktok).await;
        if post.state != State::Unknown {
            break post;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!((post.state, post.is_working, post.by_hand), (State::Published, false, false));
    assert!(post.link.is_some());
    assert_eq!(rig.fake.published().len(), 1);
}

/// The server hears that it is out and has no address yet, and then a person says "not there", who has
/// heard a moment ago that TikTok works on it.
#[tokio::test]
async fn one_that_is_out_without_an_address_cannot_be_called_missing() {
    let (rig, tiktok) = (worked_on().await, Service::Tiktok);
    assert_eq!(say(&rig, tiktok, false).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    rig.fake.behave("tiktok", Mode::NoAddress);
    rig.app.begin_asking(Duration::from_millis(100));
    while rig.post(tiktok).await.state == State::Unknown {
        say(&rig, tiktok, false).await;
        assert_ne!(rig.post(tiktok).await.state, State::Draft);
    }
    let post = rig.post(tiktok).await;
    assert_eq!((post.state, post.link, post.by_hand), (State::Published, None, false));
    assert_eq!(rig.fake.published().len(), 1);
}

#[tokio::test]
async fn no_answer_does_not_end_what_tiktok_has_said() {
    let (rig, tiktok) = (worked_on().await, Service::Tiktok);
    assert_eq!(say(&rig, tiktok, false).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    rig.fake.behave("tiktok", Mode::Lost);
    rig.app.begin_asking(Duration::from_millis(20));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(rig.post(tiktok).await.is_working);
    for _ in 0..3 {
        assert_ne!(say(&rig, tiktok, false).await.0, StatusCode::OK);
        assert_eq!(rig.post(tiktok).await.state, State::Unknown);
    }
}
