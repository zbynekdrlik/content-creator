//! "Pripojiť YouTube" on the page: to Google and back.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use cc_core::api::{Connection, Returned, Visibility};
use cc_core::{Service, State, api};
use cc_fake::Mode;
use cc_server::Door;
use reqwest::header::{CACHE_CONTROL, HeaderMap, LOCATION, ORIGIN, REFERRER_POLICY};
use reqwest::{Client, Method, StatusCode, Url};
use serde_json::{Value, json};

use crate::access::{Team, rig as rig_behind, team, token_of};
use crate::rig::{CLIP, PAGE, Rig, proposal};

const BEGIN: &str = "/api/connect/youtube";
const BACK: &str = "/api/connect/youtube/back";

/// A browser that shows where it is sent.
fn browser() -> Client {
    Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap()
}

fn login(rig: &Rig) -> PathBuf {
    rig.folder.path().join("accounts/youtube.json")
}

/// A login to YouTube as `connect` of the fake writes it, with another refresh token.
fn put_login(rig: &Rig, refresh: &str) -> String {
    let login_file = json!({ "client_id": "fake-app", "client_secret": "fake-app-word",
        "refresh_token": refresh })
    .to_string();
    std::fs::write(login(rig), &login_file).unwrap();
    login_file
}

/// Everything is connected but YouTube, and the application at Google is there.
async fn unconnected() -> Rig {
    let rig = Rig::new().await;
    prepare(&rig);
    rig
}

fn prepare(rig: &Rig) {
    std::fs::remove_file(login(rig)).unwrap();
    cc_fake::give_client(&rig.folder.path().join("accounts")).unwrap();
}

async fn begin(rig: &Rig) -> (StatusCode, Value) {
    rig.ask(Method::POST, BEGIN, &json!({ "clip": CLIP })).await
}

/// Begins a try and says yes, or no, at Google. The path is where the browser is sent then.
pub async fn at_google(told: Value) -> String {
    let consent: api::Consent = serde_json::from_value(told).unwrap();
    let answer = browser().get(consent.address).send().await.unwrap();
    assert_eq!(answer.status(), StatusCode::FOUND);
    let to = answer.headers()[LOCATION].to_str().unwrap();
    let path = to.strip_prefix(PAGE).expect("back to the page");
    assert!(path.starts_with(&format!("{BACK}?")), "{path}");
    path.into()
}

pub struct Came {
    status: StatusCode,
    headers: HeaderMap,
    pub to: String,
}

impl Came {
    /// The person is at the page again, at `clip`, and nothing of the code went with them.
    #[track_caller]
    fn is(&self, what: Returned, clip: &str) {
        assert_eq!(self.to, format!("/?youtube={}#/{clip}", what.key()));
        self.is_quiet();
    }

    #[track_caller]
    fn is_quiet(&self) {
        assert_eq!(self.status, StatusCode::SEE_OTHER);
        assert_eq!(self.headers[REFERRER_POLICY], "no-referrer");
        assert_eq!(self.headers[CACHE_CONTROL], "no-store");
    }
}

pub async fn come_back(rig: &Rig, path: &str, token: Option<&str>) -> Came {
    let mut request = browser().get(format!("{}{path}", rig.base));
    if let Some(token) = token {
        request = request.header("Cf-Access-Jwt-Assertion", token);
    }
    let answer = request.send().await.unwrap();
    let to = answer.headers()[LOCATION].to_str().unwrap().into();
    Came { status: answer.status(), headers: answer.headers().clone(), to }
}

#[tokio::test]
async fn youtube_is_connected_from_the_page_and_counts_at_once() {
    let rig = unconnected().await;
    let post = rig.post(Service::Youtube).await;
    assert_eq!((post.connection, post.can_connect), (Connection::None, true));
    assert!(!rig.post(Service::Tiktok).await.can_connect);

    let (status, told) = begin(&rig).await;
    assert_eq!(status, StatusCode::OK);
    let asked = Url::parse(told["address"].as_str().unwrap()).unwrap();
    let asked = |name: &str| asked.query_pairs().find(|(key, _)| key == name).unwrap().1;
    assert_eq!(asked("redirect_uri"), "https://klipy.example/api/connect/youtube/back");
    assert_eq!(asked("scope"), "https://www.googleapis.com/auth/youtube.upload");
    assert_eq!(asked("prompt"), "select_account consent");
    assert!(!login(&rig).exists());

    let path = at_google(told).await;
    come_back(&rig, &path, None).await.is(Returned::Connected, CLIP);
    let mode = std::fs::metadata(login(&rig)).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let post = rig.post(Service::Youtube).await;
    assert_eq!((post.connection, post.can_connect), (Connection::Ready, false));
    // The same server publishes with it.
    rig.press(Service::Youtube, &proposal()).await;
    assert_eq!(rig.result(Service::Youtube).await.state, State::Published);

    // The address is worth nothing any more.
    let kept = std::fs::read(login(&rig)).unwrap();
    come_back(&rig, &path, None).await.is(Returned::NoTry, "");
    assert_eq!(std::fs::read(login(&rig)).unwrap(), kept);
}

#[tokio::test]
async fn an_answer_with_a_wrong_state_does_nothing_and_spoils_nothing() {
    let rig = unconnected().await;
    for path in ["", "?state=&code=x", "?code=x", "?state=x&code=x", "?state=x&state=y&code=x"] {
        come_back(&rig, &format!("{BACK}{path}"), None).await.is(Returned::NoTry, "");
    }
    let first = at_google(begin(&rig).await.1).await;
    come_back(&rig, &format!("{BACK}?state=x&code=fake-code"), None).await.is(Returned::NoTry, "");
    // A new try takes the place of the old one.
    let second = at_google(begin(&rig).await.1).await;
    come_back(&rig, &first, None).await.is(Returned::NoTry, "");
    assert!(!login(&rig).exists());
    come_back(&rig, &second, None).await.is(Returned::Connected, CLIP);
}

async fn begin_as(rig: &Rig, team: &Team, who: &str) -> Value {
    let request = rig.http.post(format!("{}{BEGIN}", rig.base)).json(&json!({ "clip": CLIP }));
    let request = request.header("Cf-Access-Jwt-Assertion", token_of(team, who));
    let answer = request.send().await.unwrap();
    assert_eq!(answer.status(), StatusCode::OK);
    answer.json().await.unwrap()
}

#[tokio::test]
async fn only_the_person_who_began_can_end_it() {
    let team = team().await;
    let rig = rig_behind(&team).await;
    prepare(&rig);
    let jana = token_of(&team, "jana@example.org");
    let path = at_google(begin_as(&rig, &team, "jana@example.org").await).await;

    // Without a login: away from the address with the code, to the page that refuses them.
    for token in [None, Some("abc")] {
        let came = come_back(&rig, &path, token).await;
        came.is_quiet();
        assert_eq!(came.to, "/");
    }
    let peter = token_of(&team, "peter@example.org");
    come_back(&rig, &path, Some(&peter)).await.is(Returned::NoTry, "");
    assert!(!login(&rig).exists());
    come_back(&rig, &path, Some(&jana)).await.is(Returned::Connected, CLIP);

    let begun = rig.http.post(format!("{}{BEGIN}", rig.base)).json(&json!({ "clip": CLIP }));
    assert_eq!(begun.send().await.unwrap().status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_way_back_comes_from_google_and_nothing_else_does() {
    let rig = unconnected().await;
    let from = |request: reqwest::RequestBuilder| request.header(ORIGIN, "https://google.example");
    let begun = rig.http.post(format!("{}{BEGIN}", rig.base)).json(&json!({ "clip": CLIP }));
    assert_eq!(from(begun).send().await.unwrap().status(), StatusCode::FORBIDDEN);
    let posted = rig.http.post(format!("{}{BACK}", rig.base));
    assert_eq!(from(posted).send().await.unwrap().status(), StatusCode::FORBIDDEN);

    let path = at_google(begin(&rig).await.1).await;
    let back = from(browser().get(format!("{}{path}", rig.base))).send().await.unwrap();
    assert_eq!(back.headers()[LOCATION], format!("/?youtube=connected#/{CLIP}"));
}

#[tokio::test]
async fn a_no_at_google_connects_nothing() {
    let rig = unconnected().await;
    rig.fake.behave("google", Mode::Refuse);
    let path = at_google(begin(&rig).await.1).await;
    come_back(&rig, &path, None).await.is(Returned::Denied, CLIP);
    // The try is used up by it.
    let state = Url::parse(&format!("{PAGE}{path}")).unwrap();
    let state = state.query_pairs().find(|(name, _)| name == "state").unwrap().1.into_owned();
    let late = format!("{BACK}?state={state}&code=fake-code");
    come_back(&rig, &late, None).await.is(Returned::NoTry, "");
    assert!(!login(&rig).exists());

    // A code that Google does not know, and an error that is no "no".
    rig.fake.behave("google", Mode::Good);
    for (from, to) in [("code=fake-code", "code=another"), ("code=fake-code", "error=server_error")]
    {
        let path = at_google(begin(&rig).await.1).await.replace(from, to);
        come_back(&rig, &path, None).await.is(Returned::Failed, CLIP);
    }
    assert!(!login(&rig).exists());
    assert!(rig.post(Service::Youtube).await.can_connect);
}

#[tokio::test]
async fn a_permission_that_is_too_wide_is_not_taken() {
    let rig = unconnected().await;
    rig.fake.behave("youtube", Mode::TooMuch);
    let path = at_google(begin(&rig).await.1).await;
    come_back(&rig, &path, None).await.is(Returned::TooMuch, CLIP);
    assert!(!login(&rig).exists());
    let post = rig.post(Service::Youtube).await;
    assert_eq!((post.connection, post.can_connect), (Connection::None, true));
}

#[tokio::test]
async fn an_account_that_works_is_never_replaced() {
    let rig = Rig::new().await;
    cc_fake::give_client(&rig.folder.path().join("accounts")).unwrap();
    let before = std::fs::read(login(&rig)).unwrap();
    assert!(!rig.post(Service::Youtube).await.can_connect);
    let already = (StatusCode::CONFLICT, json!({ "why": "alreadyconnected" }));
    assert_eq!(begin(&rig).await, already);

    // It is connected in another way while the person is at Google.
    std::fs::remove_file(login(&rig)).unwrap();
    let path = at_google(begin(&rig).await.1).await;
    std::fs::write(login(&rig), &before).unwrap();
    come_back(&rig, &path, None).await.is(Returned::Already, CLIP);
    assert_eq!(std::fs::read(login(&rig)).unwrap(), before);

    // A file that nobody can read is no login that was refused.
    std::fs::write(login(&rig), "{").unwrap();
    assert!(!rig.post(Service::Youtube).await.can_connect);
    assert_eq!(begin(&rig).await, already);
    assert_eq!(std::fs::read(login(&rig)).unwrap(), b"{");
}

#[tokio::test]
async fn a_login_that_is_over_or_too_wide_can_be_replaced() {
    for (refresh, is_over) in [("fake-refresh-old", true), (cc_fake::WIDE_LOGIN, false)] {
        let rig = unconnected().await;
        let old = put_login(&rig, refresh);
        // Nobody knows yet what is wrong with it.
        assert!(!rig.post(Service::Youtube).await.can_connect);
        rig.press(Service::Youtube, &proposal()).await;
        let post = rig.result(Service::Youtube).await;
        assert_eq!((post.state, post.can_connect), (State::Failed, true), "{refresh}");
        assert_eq!(post.connection == Connection::Ready, is_over, "{refresh}");
        assert!(post.note.is_some());

        let path = at_google(begin(&rig).await.1).await;
        assert_eq!(std::fs::read_to_string(login(&rig)).unwrap(), old, "only at the end");
        come_back(&rig, &path, None).await.is(Returned::Connected, CLIP);
        let post = rig.post(Service::Youtube).await;
        assert_eq!((post.connection, post.can_connect), (Connection::Ready, false), "{refresh}");
        // "Connect it again" is not true any more.
        assert_eq!(post.note, None, "{refresh}");
        rig.press(Service::Youtube, &proposal()).await;
        assert_eq!(rig.result(Service::Youtube).await.state, State::Published, "{refresh}");
    }
}

#[tokio::test]
async fn a_login_that_works_after_all_stays() {
    let rig = Rig::new().await;
    cc_fake::give_client(&rig.folder.path().join("accounts")).unwrap();
    let before = std::fs::read(login(&rig)).unwrap();
    rig.fake.behave("youtube", Mode::LoggedOut);
    rig.press(Service::Youtube, &proposal()).await;
    assert!(rig.result(Service::Youtube).await.can_connect);
    let path = at_google(begin(&rig).await.1).await;
    rig.fake.behave("youtube", Mode::Good);
    come_back(&rig, &path, None).await.is(Returned::Already, CLIP);
    assert_eq!(std::fs::read(login(&rig)).unwrap(), before);
    assert!(!rig.post(Service::Youtube).await.can_connect);
}

#[tokio::test]
async fn a_login_that_cannot_be_written_down_is_told() {
    let rig = unconnected().await;
    let path = at_google(begin(&rig).await.1).await;
    // A folder lies where the new file is made.
    std::fs::create_dir(rig.folder.path().join("accounts/youtube.json.new")).unwrap();
    come_back(&rig, &path, None).await.is(Returned::NotKept, CLIP);
}

#[tokio::test]
async fn without_the_address_or_the_application_there_is_no_button() {
    let rig = unconnected().await;
    std::fs::remove_file(rig.folder.path().join("accounts/youtube-client.json")).unwrap();
    assert!(!rig.post(Service::Youtube).await.can_connect);
    assert_eq!(begin(&rig).await, (StatusCode::CONFLICT, json!({ "why": "notconnected" })));

    let Rig { fake, settings, folder, .. } = unconnected().await;
    std::fs::rename(folder.path().join("data"), folder.path().join("old")).unwrap();
    let door = Door::Open("Manažérka".into());
    let rig = Rig::at(None, door, fake, settings, folder, Duration::from_mins(30)).await;
    assert!(!rig.post(Service::Youtube).await.can_connect);
    assert_eq!(begin(&rig).await, (StatusCode::CONFLICT, json!({ "why": "notconnected" })));
}

#[tokio::test]
async fn a_private_upload_is_told_before_and_after() {
    let Rig { fake, mut settings, folder, .. } = Rig::new().await;
    std::fs::rename(folder.path().join("data"), folder.path().join("old")).unwrap();
    settings.youtube_privacy = "private".into();
    let rig = Rig::start(Door::Open("Manažérka".into()), fake, settings, folder).await;
    assert_eq!(rig.post(Service::Youtube).await.visibility, Visibility::Private);
    assert_eq!(rig.post(Service::Instagram).await.visibility, Visibility::Public);
    rig.press(Service::Youtube, &proposal()).await;
    let post = rig.result(Service::Youtube).await;
    assert_eq!(post.state, State::Published);
    assert!(post.note.unwrap().contains("Treba ho ešte zverejniť v YouTube Studiu."));
}

/// The program itself, with a log of everything that it and its libraries can say.
#[tokio::test]
async fn no_code_and_no_secret_reaches_the_log() {
    let rig = unconnected().await;
    let at = rig.folder.path();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let services = Url::parse(&rig.settings.google_login).unwrap();
    let log = at.join("log");
    let file = std::fs::File::create(&log).unwrap();
    let mut program = tokio::process::Command::new(env!("CARGO_BIN_EXE_cc-server"))
        .env_clear()
        .env("RUST_LOG", "trace")
        .env("CC_PORT", port.to_string())
        .env("CC_LOCAL_DEV", "Manažérka")
        .env("CC_CLIPS", at.join("clips"))
        .env("CC_DATA", at.join("data-of-the-program"))
        .env("CC_PAGE", at.join("page"))
        .env("CC_ACCOUNTS", at.join("accounts"))
        .env("CC_ADDRESS", &base)
        .env("CC_SERVICES_AT", services.origin().ascii_serialization())
        .stdout(Stdio::from(file.try_clone().unwrap()))
        .stderr(Stdio::from(file))
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let http = browser();
    for _ in 0..200 {
        if http.get(format!("{base}/api/status")).send().await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let mut states = Vec::new();
    // A stranger's code, a login that is too wide, a no, and a good one.
    for (youtube, google, code, came) in [
        (Mode::Good, Mode::Good, "code=secret-code-of-nobody", "failed"),
        (Mode::TooMuch, Mode::Good, "code=fake-code", "too-much"),
        (Mode::Good, Mode::Refuse, "error=access_denied", "denied"),
        (Mode::Good, Mode::Good, "code=fake-code", "connected"),
    ] {
        rig.fake.behave("youtube", youtube);
        rig.fake.behave("google", google);
        let begun = http.post(format!("{base}{BEGIN}")).json(&json!({ "clip": CLIP }));
        let consent: api::Consent = begun.send().await.unwrap().json().await.unwrap();
        let answer = http.get(consent.address).send().await.unwrap();
        let back = answer.headers()[LOCATION].to_str().unwrap().replace("code=fake-code", code);
        let state = Url::parse(&back).unwrap();
        states.extend(state.query_pairs().filter(|(name, _)| name == "state").map(|p| p.1.into()));
        for came in [came, "no-try"] {
            let answer = http.get(&back).send().await.unwrap();
            let to = answer.headers()[LOCATION].to_str().unwrap();
            assert!(to.starts_with(&format!("/?youtube={came}#")), "{to}");
        }
    }
    program.kill().await.unwrap();

    let log = std::fs::read_to_string(log).unwrap();
    assert!(log.contains("YouTube is connected") && log.contains("TRACE"), "{log}");
    assert_eq!(states.len(), 4);
    let secrets = ["fake-code", "secret-code", "fake-access", "fake-refresh", "fake-app-word"];
    for secret in secrets.into_iter().chain(states.iter().map(String::as_str)) {
        assert!(!log.contains(secret), "{secret} is in the log");
    }
}
