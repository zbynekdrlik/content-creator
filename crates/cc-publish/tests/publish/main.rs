//! The clients against `cc-fake`. `Settings::all_at` leaves no address of a real service.

use std::path::PathBuf;

use cc_core::{Service, Text};
use cc_fake::{Fake, Mode};
use cc_publish::{Done, Failure, Note, Services, Settings, Why};
use tempfile::TempDir;

struct Rig {
    fake: Fake,
    services: Services,
    folder: TempDir,
    video: PathBuf,
    bytes: Vec<u8>,
}

impl Rig {
    async fn of_size(size: usize) -> Self {
        let fake = Fake::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = fake.clone().router();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let folder = tempfile::tempdir().unwrap();
        cc_fake::connect(folder.path()).unwrap();
        // Bytes that show when a part is missing, comes twice, or is in another place.
        let bytes: Vec<u8> = (0..size).map(|n| (n % 251) as u8).collect();
        let video = folder.path().join("clip.mp4");
        std::fs::write(&video, &bytes).unwrap();
        let services = Services::new(Some(folder.path().into()), Settings::all_at(&base)).unwrap();
        Self { fake, services, folder, video, bytes }
    }

    async fn new() -> Self {
        Self::of_size(100_000).await
    }

    async fn press(&self, service: Service) -> Result<Done, Failure> {
        let text = Text { title: "Názov 🚗".into(), text: "Popis & #viera\nriadok".into() };
        self.services.publish(service, &self.video, &text).await
    }

    /// What came is what was sent, and once.
    fn is_out_once(&self, service: Service) {
        let out = self.fake.published();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].service, service.key());
        assert!(out[0].bytes == self.bytes, "the bytes are others: {}", out[0].bytes.len());
        match service {
            Service::Youtube => assert_eq!(out[0].title, "Názov 🚗"),
            Service::Tiktok => return assert_eq!(out[0].text, ""),
            Service::Instagram | Service::Facebook => {}
        }
        assert_eq!(out[0].text, "Popis & #viera\nriadok");
    }
}

#[tokio::test]
async fn it_goes_out_as_it_is() {
    for (service, link, note) in [
        (Service::Youtube, Some("https://www.youtube.com/shorts/video0"), None),
        (Service::Instagram, Some("https://www.instagram.com/reel/fake0/"), None),
        (Service::Facebook, None, None),
        (Service::Tiktok, None, Some(Note::InInbox)),
    ] {
        let rig = Rig::new().await;
        let done = rig.press(service).await.unwrap();
        assert_eq!((done.link.as_deref(), done.note), (link, note));
        rig.is_out_once(service);
    }
}

#[tokio::test]
async fn a_large_video_goes_to_tiktok_in_parts() {
    let rig = Rig::of_size(70_000_123).await;
    rig.press(Service::Tiktok).await.unwrap();
    rig.is_out_once(Service::Tiktok);
}

#[tokio::test]
async fn tiktok_gives_a_new_login_at_every_use() {
    let rig = Rig::new().await;
    for _ in 0..3 {
        rig.press(Service::Tiktok).await.unwrap();
    }
    let kept = std::fs::read_to_string(rig.folder.path().join("tiktok.json")).unwrap();
    assert!(kept.contains("fake-refresh-3"), "{kept}");
}

#[tokio::test]
async fn a_refusal_is_certain() {
    for service in Service::ALL {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::Refuse);
        let failure = rig.press(service).await.unwrap_err();
        assert!(failure.is_certain);
        assert_eq!(failure.why, Why::Refused, "{service:?}: {}", failure.answer);
        assert_eq!(rig.fake.published(), []);
    }
}

#[tokio::test]
async fn a_login_that_is_over_is_told_apart() {
    for service in Service::ALL {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::LoggedOut);
        let failure = rig.press(service).await.unwrap_err();
        assert_eq!((failure.is_certain, failure.why), (true, Why::Login), "{service:?}");
    }
}

#[tokio::test]
async fn an_answer_that_never_comes_is_not_called_a_failure() {
    for service in Service::ALL {
        let rig = Rig::new().await;
        rig.fake.behave(service.key(), Mode::Lost);
        let failure = rig.press(service).await.unwrap_err();
        assert!(!failure.is_certain, "{service:?}: {}", failure.answer);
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
        let rig = Rig::of_size(if service == Service::Tiktok { 70_000_000 } else { 1000 }).await;
        rig.fake.behave(service.key(), Mode::Half);
        let failure = rig.press(service).await.unwrap_err();
        assert_eq!((failure.is_certain, failure.why), (true, Why::Unreachable), "{service:?}");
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
        assert!(failure.is_certain && failure.answer.contains(answer), "{}", failure.answer);
    }
}

#[tokio::test]
async fn a_service_that_is_not_there_gets_nothing() {
    let rig = Rig::new().await;
    // A port that was free a moment ago.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let nowhere = Settings::all_at(&format!("http://127.0.0.1:{port}"));
    let services = Services::new(Some(rig.folder.path().into()), nowhere).unwrap();
    for service in Service::ALL {
        let failure = services.publish(service, &rig.video, &Text::default()).await.unwrap_err();
        assert_eq!((failure.is_certain, failure.why), (true, Why::Unreachable));
        assert!(!failure.answer.contains("127.0.0.1:"), "{}", failure.answer);
    }
}

#[tokio::test]
async fn an_account_counts_when_its_file_can_be_read() {
    let folder = tempfile::tempdir().unwrap();
    let settings = || Settings::all_at("http://127.0.0.1:9");
    let services = Services::new(Some(folder.path().into()), settings()).unwrap();
    let connected = |services: &Services| Service::ALL.map(|s| services.is_connected(s));
    assert_eq!(connected(&services), [false; 4]);
    cc_fake::connect(folder.path()).unwrap();
    assert_eq!(connected(&services), [true; 4]);
    std::fs::write(folder.path().join("youtube.json"), "{").unwrap();
    assert_eq!(connected(&services), [true, true, false, true]);
    assert_eq!(connected(&Services::new(None, settings()).unwrap()), [false; 4]);
    let video = folder.path().join("youtube.json");
    let failure = services.publish(Service::Youtube, &video, &Text::default()).await.unwrap_err();
    assert_eq!((failure.is_certain, failure.why), (true, Why::Login));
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
        assert!(!failure.is_certain, "{service:?} is out: {}", failure.answer);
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
    assert!(!failure.is_certain, "it is out: {}", failure.answer);
    rig.is_out_once(Service::Youtube);
}
