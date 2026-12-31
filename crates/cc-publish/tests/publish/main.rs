//! The clients against `cc-fake`. `Settings::all_at` leaves no address of a real service.

mod comments;
mod reading;

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::Mutex;

use cc_core::api::Connection;
use cc_core::{Service, Text};
use cc_fake::{Fake, Mode};
use cc_publish::{Done, Failure, GoogleLogin, Note, Said, Services, Settings, Videos, Why};
use tempfile::TempDir;

struct Rig {
    fake: Fake,
    services: Services,
    folder: TempDir,
    video: PathBuf,
    bytes: Vec<u8>,
    settings: Settings,
    /// What was written down before the video went out.
    place: Mutex<Option<String>>,
}

impl Rig {
    async fn of(bytes: Vec<u8>) -> Self {
        let fake = Fake::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = fake.clone().router();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let folder = tempfile::tempdir().unwrap();
        cc_fake::connect(folder.path()).unwrap();
        let video = folder.path().join("clip.mp4");
        std::fs::write(&video, &bytes).unwrap();
        let settings = Settings { is_facebook_on: true, ..Settings::all_at(&base) };
        let services = Services::new(Some(folder.path().into()), settings.clone()).unwrap();
        Self { fake, services, folder, video, bytes, settings, place: Mutex::default() }
    }

    async fn of_size(size: usize) -> Self {
        Self::of(cc_fake::video(60, size)).await
    }

    async fn new() -> Self {
        Self::of_size(100_000).await
    }

    async fn press(&self, service: Service) -> Result<Done, Failure> {
        let text = Text { title: "Názov 🚗".into(), text: "Popis & #viera\nriadok".into() };
        let video = Videos::default().open(&self.video).unwrap();
        let keep = |place: &str| {
            *self.place.lock().unwrap() = Some(place.into());
            Ok(())
        };
        self.services.publish(service, &video, &text, &keep).await
    }

    fn place(&self) -> String {
        self.place.lock().unwrap().clone().expect("nothing was written down")
    }

    /// What came is what was sent, and once.
    fn is_out_once(&self, service: Service) {
        let out = self.fake.published();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].service, service.key());
        assert!(out[0].bytes == self.bytes, "the bytes are others: {}", out[0].bytes.len());
        match service {
            Service::Youtube => assert_eq!(out[0].title, "Názov 🚗"),
            _ => assert_eq!(out[0].title, ""),
        }
        assert_eq!(out[0].text, "Popis & #viera\nriadok");
    }
}

#[tokio::test]
async fn it_goes_out_as_it_is() {
    for (service, link, note) in [
        (Service::Youtube, Some("https://www.youtube.com/shorts/video0"), None),
        (Service::Instagram, Some("https://www.instagram.com/reel/fake0/"), None),
        (Service::Facebook, Some("https://www.facebook.com/reel/v0/"), None),
        (Service::Facebook2, Some("https://www.facebook.com/reel/v0/"), None),
        (Service::Tiktok, Some("https://www.tiktok.com/@ucet/video/0"), None),
    ] {
        let rig = Rig::new().await;
        let done = rig.press(service).await.unwrap();
        assert_eq!((done.link.as_deref(), done.note), (link, note));
        rig.is_out_once(service);
    }
}

#[tokio::test]
async fn each_page_on_facebook_has_its_own_login() {
    let rig = Rig::new().await;
    std::fs::remove_file(rig.folder.path().join("facebook.json")).unwrap();
    assert!(rig.press(Service::Facebook).await.unwrap_err().is_certain());
    assert_eq!(rig.fake.published(), []);
    rig.press(Service::Facebook2).await.unwrap();
    rig.is_out_once(Service::Facebook2);
}

#[tokio::test]
async fn tiktok_tells_that_a_model_has_made_pictures() {
    for is_made_with_ai in [false, true] {
        let rig = Rig::new().await;
        let video = Videos::default().open(&rig.video).unwrap().made_with_ai(is_made_with_ai);
        let text = Text { title: String::new(), text: "Popis".into() };
        rig.services.publish(Service::Tiktok, &video, &text, &|_| Ok(())).await.unwrap();
        assert_eq!(rig.fake.published()[0].title, if is_made_with_ai { "AI" } else { "" });
    }
}

/// What could not be written down could not be asked for later, so it stays a draft.
#[tokio::test]
async fn tiktok_gets_nothing_that_is_not_written_down() {
    let rig = Rig::new().await;
    let video = Videos::default().open(&rig.video).unwrap();
    let keep = |_: &str| Err("the disk is full".into());
    let failure = rig.services.publish(Service::Tiktok, &video, &Text::default(), &keep).await;
    assert!(failure.unwrap_err().is_certain());
    assert_eq!(rig.fake.published(), []);
    assert!(!rig.fake.calls().iter().any(|call| call.starts_with("PATCH")));
}

#[tokio::test]
async fn a_refusal_is_certain() {
    for service in Service::ALL {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::Refuse);
        let failure = rig.press(service).await.unwrap_err();
        assert!(failure.is_certain());
        assert_eq!(failure.why(), Why::Refused, "{service:?}: {}", failure.answer());
        assert_eq!(rig.fake.published(), []);
    }
}

#[tokio::test]
async fn a_login_that_is_over_is_told_apart() {
    for service in Service::ALL {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::LoggedOut);
        let failure = rig.press(service).await.unwrap_err();
        assert_eq!((failure.is_certain(), failure.why()), (true, Why::Login), "{service:?}");
    }
}

#[tokio::test]
async fn an_answer_that_never_comes_is_not_called_a_failure() {
    for service in Service::ALL {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::Lost);
        let failure = rig.press(service).await.unwrap_err();
        assert!(!failure.is_certain(), "{service:?}: {}", failure.answer());
        assert_eq!(rig.fake.published().len(), 1);
    }
}

#[tokio::test]
async fn a_lost_answer_is_asked_for_and_nothing_goes_twice() {
    for service in Service::ALL {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::LostButTold);
        rig.press(service).await.unwrap();
        rig.is_out_once(service);
    }
}

#[tokio::test]
async fn a_break_in_the_middle() {
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Half);
    rig.press(Service::Youtube).await.unwrap();
    rig.is_out_once(Service::Youtube);

    for service in [Service::Instagram, Service::Facebook, Service::Tiktok] {
        let rig = Rig::of_size(1000).await;
        rig.fake.behave(service.key(), Mode::Half);
        let failure = rig.press(service).await.unwrap_err();
        assert_eq!((failure.is_certain(), failure.why()), (true, Why::Unreachable), "{service:?}");
        assert_eq!(rig.fake.published(), []);
    }
}

#[tokio::test]
async fn what_is_out_but_not_as_asked_is_told() {
    for (service, note) in
        [(Service::Youtube, Note::NotPublic), (Service::Instagram, Note::NoCaption)]
    {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::Partly);
        assert_eq!(rig.press(service).await.unwrap().note, Some(note));
    }
    // These two take the video and find a fault in it later.
    for (service, answer) in
        [(Service::Tiktok, "frame_rate_check_failed"), (Service::Facebook, "Resolution too low.")]
    {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::Partly);
        let failure = rig.press(service).await.unwrap_err();
        assert!(failure.is_certain() && failure.answer().contains(answer), "{}", failure.answer());
    }
}

#[tokio::test]
async fn a_service_that_is_not_there_gets_nothing() {
    let rig = Rig::new().await;
    // A port that was free a moment ago.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let nowhere =
        Settings { is_facebook_on: true, ..Settings::all_at(&format!("http://127.0.0.1:{port}")) };
    let video = Videos::default().open(&rig.video).unwrap();
    let services = Services::new(Some(rig.folder.path().into()), nowhere).unwrap();
    for service in Service::ALL {
        let failure =
            services.publish(service, &video, &Text::default(), &|_| Ok(())).await.unwrap_err();
        assert_eq!((failure.is_certain(), failure.why()), (true, Why::Unreachable));
        assert!(!failure.answer().contains("127.0.0.1:"), "{}", failure.answer());
    }
}

#[tokio::test]
async fn an_account_counts_when_its_file_can_be_read() {
    use Connection::{ByHand, None, Ready};
    let folder = tempfile::tempdir().unwrap();
    let settings = Settings::all_at("http://127.0.0.1:9");
    let services = Services::new(Some(folder.path().into()), settings.clone()).unwrap();
    let connected = |services: &Services| Service::ALL.map(|s| services.connection(s));
    assert_eq!(connected(&services), [None, ByHand, ByHand, None, None]);
    cc_fake::connect(folder.path()).unwrap();
    // Facebook is off although its login is there.
    assert_eq!(connected(&services), [Ready, ByHand, ByHand, Ready, Ready]);
    std::fs::write(folder.path().join("youtube.json"), "{").unwrap();
    assert_eq!(connected(&services), [Ready, ByHand, ByHand, None, Ready]);
    assert_eq!(
        connected(&Services::new(Option::None, settings).unwrap()),
        [None, ByHand, ByHand, None, None]
    );
    let video = Videos::default().open(&folder.path().join("youtube.json")).unwrap();
    for service in [Service::Youtube, Service::Facebook, Service::Facebook2] {
        let result = services.publish(service, &video, &Text::default(), &|_| Ok(())).await;
        assert!(result.unwrap_err().is_certain());
    }
}

#[tokio::test]
async fn an_error_after_the_publishing_call_is_looked_into() {
    for service in [Service::Instagram, Service::Facebook] {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::ErrorButOut);
        assert!(rig.press(service).await.is_ok(), "{service:?}: it is out");
        rig.is_out_once(service);

        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::ErrorAndLost);
        let failure = rig.press(service).await.unwrap_err();
        assert!(!failure.is_certain(), "{service:?} is out: {}", failure.answer());
    }
}

#[tokio::test]
async fn youtube_that_has_every_byte_is_only_asked_again() {
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Whole);
    assert!(rig.press(Service::Youtube).await.is_ok(), "it is out");
    rig.is_out_once(Service::Youtube);

    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::WholeAndLost);
    let failure = rig.press(Service::Youtube).await.unwrap_err();
    assert!(!failure.is_certain(), "it is out: {}", failure.answer());
    rig.is_out_once(Service::Youtube);
}

#[tokio::test]
async fn a_login_that_may_do_more_is_not_used() {
    for service in Service::ALL {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::TooMuch);
        assert_eq!(rig.services.check(service).await.unwrap_err().why, Why::TooMuch, "{service:?}");
        assert!(matches!(rig.services.connection(service), Connection::Refused(_)));
        // It is asked again at the press, and nothing of the upload begins.
        let failure = rig.press(service).await.unwrap_err();
        assert_eq!((failure.is_certain(), failure.why()), (true, Why::TooMuch));
        let calls = rig.fake.calls();
        let only = ["/google/token", "/google/tokeninfo", "/graph/debug_token", "/accounts/{id}"];
        assert!(calls.iter().all(|call| only.iter().any(|end| call.ends_with(end))), "{calls:?}");
        // Connected anew with less, it counts at once.
        rig.fake.behave(service.key(), Mode::Good);
        rig.services.check(service).await.unwrap();
        assert_eq!(rig.services.connection(service), Connection::Ready);
    }
}

/// The owner's condition: nothing is deleted and nothing old is changed. Whoever adds a call has to
/// add it here, and so has to think of that.
#[tokio::test]
async fn there_are_no_other_calls_than_these() {
    let allowed = BTreeSet::from([
        "POST /google/token",
        "POST /google/tokeninfo",
        "POST /youtube/upload/youtube/v3/videos",
        "PUT /youtube/session/{id}",
        "GET /graph/debug_token",
        "POST /graph/{node}/media",
        "GET /graph/{node}",
        "POST /graph/{node}/media_publish",
        "POST /graph/{node}/video_reels",
        "POST /rupload/facebook/{id}",
        "GET /zernio/accounts/{id}",
        // The list of videos, only to be read: the owner's decision of 31.12.2026 (#15).
        "GET /zernio/accounts/{id}/posts",
        // Our own draft at Zernio, and the one call that publishes it.
        "POST /zernio/posts",
        "PATCH /zernio/posts/{id}",
        "GET /zernio/posts/{id}",
    ]);
    let mut made = BTreeSet::new();
    for service in Service::ALL {
        for mode in Mode::ALL {
            let rig = Rig::new().await;
            rig.fake.behave(service.key(), mode);
            let _ = rig.press(service).await;
            let _ = rig.services.check(service).await;
            let place = rig.place.lock().unwrap().clone();
            let _ = look(&rig.services, service, &place.unwrap_or_default(), false).await;
            let _ = rig.services.on_tiktok().await;
            made.extend(rig.fake.calls());
        }
    }
    assert_eq!(made.iter().map(String::as_str).collect::<BTreeSet<_>>(), allowed);
}

#[tokio::test]
async fn the_videos_on_tiktok_are_only_read() {
    let rig = Rig::new().await;
    assert_eq!(rig.services.on_tiktok().await.unwrap(), []);
    rig.fake.behave("tiktok", Mode::ByHand);
    let all = rig.services.on_tiktok().await.unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].text, "Aká je tvoja rýchlosť?");
    assert_eq!(all[0].link, "https://www.tiktok.com/@ucet/video/by-hand");
    assert_eq!(all[0].at, "2026-12-29T08:12:27Z".parse().ok());
    // Not known is not the same as empty.
    rig.fake.behave("tiktok", Mode::Broken);
    assert!(rig.services.on_tiktok().await.is_err());
    std::fs::remove_file(rig.folder.path().join("tiktok.json")).unwrap();
    assert!(rig.services.on_tiktok().await.is_err());
    let calls: BTreeSet<_> = rig.fake.calls().into_iter().collect();
    // The first says what the login may do.
    let only = ["GET /zernio/accounts/{id}", "GET /zernio/accounts/{id}/posts"];
    assert_eq!(calls, only.map(ToOwned::to_owned).into());
}

#[tokio::test]
async fn a_login_that_may_do_too_much_does_not_read_the_videos_either() {
    let rig = Rig::new().await;
    rig.fake.behave("tiktok", Mode::TooMuch);
    let trouble = rig.services.on_tiktok().await.unwrap_err();
    assert_eq!(trouble.why, Why::TooMuch);
    assert!(!rig.fake.calls().iter().any(|call| call == "GET /zernio/accounts/{id}/posts"));
}

#[tokio::test]
async fn no_secret_comes_out_with_an_answer() {
    for service in Service::ALL {
        for mode in Mode::ALL {
            let rig = Rig::new().await;
            rig.fake.behave(service.key(), mode);
            let answer = match rig.press(service).await {
                Ok(done) => done.answer,
                Err(failure) => failure.answer().to_owned(),
            };
            for secret in
                ["fake-access", "fake-app-word", "fake-refresh", "/session/", "upload_token"]
            {
                assert!(!answer.contains(secret), "{service:?} {mode:?}: {answer}");
            }
        }
    }
}

#[tokio::test]
async fn what_was_written_down_is_enough_to_ask_later() {
    for service in Service::ALL {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::Lost);
        assert!(!rig.press(service).await.unwrap_err().is_certain());
        let place = rig.place();
        let look = || look(&rig.services, service, &place, false);
        assert!(!look().await.unwrap_err().is_certain(), "{service:?} still says nothing");
        rig.fake.behave(service.key(), Mode::Good);
        assert!(look().await.is_ok(), "{service:?} says it now");
        rig.is_out_once(service);
    }
    // Half of a video is surely not out.
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Half);
    let video = Videos::default().open(&rig.video).unwrap();
    let place = Mutex::new(String::new());
    let keep = |new: &str| {
        *place.lock().unwrap() = new.into();
        Err("the disk is full".into())
    };
    let text = Text::default();
    let publish = rig.services.publish(Service::Youtube, &video, &text, &keep);
    let failure = publish.await.unwrap_err();
    assert!(failure.is_certain(), "what cannot be written down does not go out");
    let place = place.lock().unwrap().clone();
    assert!(look(&rig.services, Service::Youtube, &place, true).await.unwrap_err().is_certain());
    assert_eq!(rig.fake.published(), []);
}

#[tokio::test]
async fn instagram_that_stumbles_is_waited_for() {
    let rig = Rig::new().await;
    rig.fake.behave("instagram", Mode::Stutter);
    rig.press(Service::Instagram).await.unwrap();
    rig.is_out_once(Service::Instagram);
    let begun = rig.fake.calls().iter().filter(|call| *call == "POST /graph/{node}/media").count();
    assert_eq!(begun, 1);
}

#[tokio::test]
async fn instagram_takes_a_clip_as_long_as_ours() {
    for seconds in [15, 55, 62] {
        let rig = Rig::of(cc_fake::video(seconds, 100_000)).await;
        rig.press(Service::Instagram).await.unwrap();
        rig.is_out_once(Service::Instagram);
    }
}

/// As `airuleset.py share --public` says it.
#[tokio::test]
async fn words_behind_the_public_address_are_no_part_of_it() {
    let mut rig = Rig::new().await;
    let told = "a line before\nhttps://files.invalid%s   [platí 14 dní]\n";
    let share = vec!["printf".into(), told.into()];
    let settings = Settings { share, ..rig.settings.clone() };
    rig.services = Services::new(Some(rig.folder.path().into()), settings).unwrap();
    rig.press(Service::Instagram).await.unwrap();
    rig.is_out_once(Service::Instagram);
}

/// Instagram gets the video from an address, and without one nothing begins.
#[tokio::test]
async fn without_a_public_address_nothing_goes_to_instagram() {
    let commands: [&[&str]; 5] =
        [&[], &["false"], &["true"], &["echo", "http://plain.example"], &["/no/such/program"]];
    for share in commands {
        let mut rig = Rig::new().await;
        let share = share.iter().map(ToString::to_string).collect();
        let settings = Settings { share, ..rig.settings.clone() };
        rig.services = Services::new(Some(rig.folder.path().into()), settings).unwrap();
        let failure = rig.press(Service::Instagram).await.unwrap_err();
        assert_eq!((failure.is_certain(), failure.why()), (true, Why::Link), "{failure:?}");
        assert_eq!(rig.fake.calls(), ["GET /graph/debug_token"]);
    }
}

#[tokio::test]
async fn facebook_takes_ninety_seconds() {
    let rig = Rig::of(cc_fake::video(90, 1000)).await;
    rig.press(Service::Facebook).await.unwrap();
    let rig = Rig::of(cc_fake::video(91, 1000)).await;
    let failure = rig.press(Service::Facebook).await.unwrap_err();
    assert_eq!((failure.is_certain(), failure.why()), (true, Why::TooLong));
    assert!(!rig.fake.calls().iter().any(|call| call.contains("video_reels")));
    let rig = Rig::of(b"no video".to_vec()).await;
    assert_eq!(rig.press(Service::Facebook).await.unwrap_err().why(), Why::File);
}

#[test]
fn a_fingerprint_is_of_the_bytes() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("clip.mp4");
    let videos = Videos::default();
    std::fs::write(&path, "abc").unwrap();
    let first = videos.open(&path).unwrap();
    // As `sha256sum` has it.
    assert!(first.fingerprint().starts_with("ba7816bf8f01cfea"));
    assert_eq!(videos.open(&path).unwrap().fingerprint(), first.fingerprint());

    // Another file in its place: the open one is still the old one.
    std::fs::write(folder.path().join("new"), "abd").unwrap();
    std::fs::rename(folder.path().join("new"), &path).unwrap();
    assert_ne!(videos.open(&path).unwrap().fingerprint(), first.fingerprint());

    let open = videos.open(&path).unwrap();
    assert!(open.is_untouched());
    std::fs::write(&path, "abe").unwrap();
    assert!(!open.is_untouched());
}

async fn look(
    services: &Services,
    service: Service,
    place: &str,
    is_patient: bool,
) -> Result<Done, Failure> {
    if is_patient {
        services.look(service, place).await
    } else {
        match services.look_now(service, place).await.expect("nobody else is there") {
            Said::Sure(result) => result,
            other => Err(Failure::unknown(format!("{other:?}"))),
        }
    }
}

/// What a person's browser does with the address: Google sends it back with a code.
async fn consent(address: &str) -> Vec<(String, String)> {
    let http =
        reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let answer = http.get(address).send().await.unwrap();
    assert_eq!(answer.status(), 302);
    let back = reqwest::Url::parse(answer.headers()["location"].to_str().unwrap()).unwrap();
    back.query_pairs().into_owned().collect()
}

#[tokio::test]
async fn youtube_is_connected_with_the_one_permission() {
    let rig = Rig::new().await;
    let folder = rig.folder.path();
    let login = || GoogleLogin::new(folder, "http://127.0.0.1:1/".into(), rig.settings.clone());
    std::fs::remove_file(folder.join("youtube.json")).unwrap();
    assert!(login().is_err(), "without the application at Google");
    cc_fake::give_client(folder).unwrap();

    // Somebody else's answer, a code of nobody, and a login that may do too much.
    let first = login().unwrap();
    let back = consent(&first.address().unwrap()).await;
    let (state, code) = (&back[0].1, &back[1].1);
    assert!(first.finish("another", code).await.is_err());
    let error = first.finish(state, "another-code").await.unwrap_err();
    assert!(!error.contains("fake-app-word"), "{error}");
    let other = login().unwrap();
    assert!(!other.is_ours(state));
    assert!(other.finish(state, code).await.is_err());
    rig.fake.behave("youtube", Mode::TooMuch);
    assert!(first.finish(state, code).await.unwrap_err().contains("youtube.force-ssl"));
    assert!(!folder.join("youtube.json").exists());

    rig.fake.behave("youtube", Mode::Good);
    first.finish(state, code).await.unwrap();
    let mode = std::fs::metadata(folder.join("youtube.json")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    rig.press(Service::Youtube).await.unwrap();
}

/// Our own trouble says nothing about a video that may be out.
#[tokio::test]
async fn review_account_gone() {
    for service in Service::ALL {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::Lost);
        assert!(!rig.press(service).await.unwrap_err().is_certain());
        let login = rig.folder.path().join(format!("{}.json", service.key()));
        std::fs::remove_file(login).unwrap();
        for is_patient in [false, true] {
            let failure = look(&rig.services, service, &rig.place(), is_patient).await.unwrap_err();
            assert!(!failure.is_certain(), "{service:?} is out: {}", failure.answer());
        }
    }
    let rig = Rig::new().await;
    rig.fake.behave("facebook", Mode::Lost);
    assert!(!rig.press(Service::Facebook).await.unwrap_err().is_certain());
    let off = Settings { is_facebook_on: false, ..rig.settings.clone() };
    let services = Services::new(Some(rig.folder.path().into()), off).unwrap();
    let failure = look(&services, Service::Facebook, &rig.place(), false).await.unwrap_err();
    assert!(!failure.is_certain(), "it is out: {}", failure.answer());
}

/// The same file is written over while it is uploaded.
#[tokio::test]
async fn review_overwritten() {
    {
        let (service, mode, size) = (Service::Youtube, Mode::Half, 100_000);
        let mut rig = Rig::of_size(size).await;
        let wait = Some(std::time::Duration::from_millis(700));
        let slow = Settings { wait, ..rig.settings.clone() };
        rig.services = Services::new(Some(rig.folder.path().into()), slow).unwrap();
        rig.fake.behave(service.key(), mode);
        let change = async {
            while !rig.fake.calls().iter().any(|call| call.starts_with("PUT")) {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            std::fs::write(&rig.video, vec![b'N'; size + 20_000]).unwrap();
        };
        let (result, ()) = tokio::join!(rig.press(service), change);
        assert!(result.is_err(), "{service:?}");
        assert_eq!(rig.fake.published().len(), 0, "{service:?}: a mixed video is out");
    }
}

#[tokio::test]
async fn review_not_ready_but_out() {
    let rig = Rig::new().await;
    rig.fake.behave("instagram", Mode::NotReadyButOut);
    let result = rig.press(Service::Instagram).await;
    assert!(result.is_ok(), "it is out: {result:?}");
    rig.is_out_once(Service::Instagram);
}

/// After a restart one answer may be older than the bytes that are still under way.
#[tokio::test]
async fn review_one_count_of_bytes_is_not_enough() {
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Half);
    let video = Videos::default().open(&rig.video).unwrap();
    let place = Mutex::new(String::new());
    let keep = |new: &str| {
        *place.lock().unwrap() = new.into();
        Err("the disk is full".into())
    };
    let text = Text::default();
    assert!(rig.services.publish(Service::Youtube, &video, &text, &keep).await.is_err());
    let place = place.lock().unwrap().clone();
    let once = look(&rig.services, Service::Youtube, &place, false).await.unwrap_err();
    assert!(!once.is_certain(), "{}", once.answer());
    // The same count after a while: nobody sends any more, and an unfinished upload is no video.
    let twice = look(&rig.services, Service::Youtube, &place, true).await.unwrap_err();
    assert!(twice.is_certain(), "{}", twice.answer());
}

#[tokio::test]
async fn review_an_odd_answer_is_not_remembered() {
    for service in Service::ALL {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::NoScopes);
        assert!(rig.press(service).await.unwrap_err().is_certain(), "{service:?}");
        assert_eq!(rig.fake.published(), []);
        assert_eq!(rig.services.connection(service), Connection::Ready, "{service:?}");
    }
}

/// Somebody connects the account anew while the old login is still being looked at.
#[tokio::test]
async fn review_a_new_login_is_not_refused_for_the_old_one() {
    for service in Service::ALL {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::SlowTooMuch);
        let login = rig.folder.path().join(format!("{}.json", service.key()));
        let new = std::fs::read(&login).unwrap();
        let connect = async {
            while rig.fake.calls().is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            std::fs::write(&login, &new).unwrap();
        };
        let (checked, ()) = tokio::join!(rig.services.check(service), connect);
        assert!(checked.is_err());
        assert_eq!(rig.services.connection(service), Connection::Ready, "{service:?}");
        assert_eq!(std::fs::read(&login).unwrap(), new, "{service:?}: the new login is lost");
    }
}
