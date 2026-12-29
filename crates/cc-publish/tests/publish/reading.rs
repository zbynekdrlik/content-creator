//! What only reads YouTube.

use std::collections::BTreeSet;

use cc_core::Service;
use cc_core::api::{Purpose, Visibility};
use cc_core::stats::{Comments, Login, Span};
use cc_fake::Mode;
use cc_publish::{NoNumbers, NotConnected, ReadVideo, Why};

use crate::Rig;

const VIDEO: &str = "video0";

/// With a video that is out, the login that reads and the key.
async fn rig() -> Rig {
    let rig = Rig::new().await;
    rig.press(Service::Youtube).await.unwrap();
    cc_fake::connect_reading(rig.folder.path()).unwrap();
    cc_fake::give_key(rig.folder.path()).unwrap();
    rig
}

async fn read(rig: &Rig) -> Result<ReadVideo, NoNumbers> {
    let read = rig.services.reading.read(&[VIDEO.into()]).await?;
    assert_eq!(read.channel, "Skúšobný kanál");
    Ok(read.videos[VIDEO].clone())
}

#[tokio::test]
async fn the_numbers_of_now_and_of_each_day_are_read() {
    let rig = rig().await;
    let ReadVideo::Ours(counted, None) = read(&rig).await.unwrap() else { panic!("not ours") };
    assert_eq!((counted.now.views, counted.now.likes), (Some(1204), Some(87)));
    // YouTube says these only by day.
    assert_eq!((counted.now.shares, counted.now.minutes), (None, None));
    let last = counted.days.last().map(|day| day.date);
    let week = Span::Week.numbers(&counted, last);
    // One of the seven days was not given.
    assert_eq!((week.views, week.shares, week.minutes), (Some(120), Some(6), Some(30)));
    assert_eq!(week.comments, Some(0));
    assert_eq!(counted.visibility, Visibility::Public);
    assert_eq!(rig.services.reading.login(), Login::Ready);
}

#[tokio::test]
async fn more_videos_than_fit_in_one_question() {
    let rig = rig().await;
    let ids: Vec<String> = (0..51).map(|id| format!("video{id}")).collect();
    let read = rig.services.reading.read(&ids).await.unwrap();
    // The others are not out, so they are missing and no zeros.
    assert_eq!(read.videos.keys().collect::<Vec<_>>(), [VIDEO]);
    let asked = |call: &str| rig.fake.calls().iter().filter(|made| made.contains(call)).count();
    assert_eq!((asked("/v3/videos") - 1, asked("reports")), (2, 1), "one was the upload");
}

#[tokio::test]
async fn what_youtube_leaves_out_is_missing() {
    let rig = rig().await;
    let with = async |mode| {
        rig.fake.behave("youtube-read", mode);
        rig.services.reading.read(&[VIDEO.into()]).await.map(|read| read.videos)
    };
    let ReadVideo::Ours(off, None) = &with(Mode::Off).await.unwrap()[VIDEO] else { panic!() };
    assert_eq!((off.now.views, off.now.likes, off.now.comments), (Some(1204), None, None));
    let ReadVideo::Ours(empty, None) = &with(Mode::Empty).await.unwrap()[VIDEO] else { panic!() };
    assert!(empty.days.is_empty());
    // The present numbers are there although the days are not.
    let ReadVideo::Ours(some, why) = &with(Mode::NoDays).await.unwrap()[VIDEO] else { panic!() };
    assert_eq!((some.now.views, *why), (Some(1204), Some(NoNumbers::Silent)));
    let ReadVideo::Ours(own, _) = &with(Mode::Private).await.unwrap()[VIDEO] else { panic!() };
    assert_eq!(own.visibility, Visibility::Private);
    let other = ReadVideo::OtherChannel("Iný kanál".into());
    assert_eq!(with(Mode::OtherChannel).await.unwrap()[VIDEO], other);
    assert!(with(Mode::Missing).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_login_that_is_not_to_be_used_is_told_and_no_other_fault_is_blamed_on_it() {
    let rig = rig().await;
    for (mode, why, is_refused) in [
        (Mode::TooMuch, NoNumbers::TooMuch, true),
        (Mode::Partly, NoNumbers::TooLittle, true),
        (Mode::LoggedOut, NoNumbers::Over, true),
        (Mode::NoChannel, NoNumbers::NoChannel, true),
        (Mode::NoScopes, NoNumbers::Silent, false),
        (Mode::Quota, NoNumbers::Quota, false),
        (Mode::NotEnabled, NoNumbers::NotEnabled, false),
        (Mode::Lost, NoNumbers::Silent, false),
        (Mode::Refuse, NoNumbers::Silent, false),
    ] {
        rig.fake.behave("youtube-read", Mode::Good);
        read(&rig).await.unwrap();
        rig.fake.behave("youtube-read", mode);
        assert_eq!(read(&rig).await.unwrap_err(), why, "{mode:?}");
        let refused = Login::Refused(why.words().into());
        let login = if is_refused { refused } else { Login::Ready };
        assert_eq!(rig.services.reading.login(), login, "{mode:?}");
    }
    // Another login has nothing to do with that.
    rig.fake.behave("youtube-read", Mode::LoggedOut);
    read(&rig).await.unwrap_err();
    std::fs::remove_file(rig.folder.path().join("youtube-read.json")).unwrap();
    assert_eq!(rig.services.reading.login(), Login::None);
    assert_eq!(read(&rig).await.unwrap_err(), NoNumbers::Over);
}

#[tokio::test]
async fn the_login_that_publishes_is_not_used_for_reading_and_the_other_way_round() {
    let rig = rig().await;
    let at = |name: &str| rig.folder.path().join(name);
    std::fs::copy(at("youtube.json"), at("youtube-read.json")).unwrap();
    assert_eq!(read(&rig).await.unwrap_err(), NoNumbers::TooMuch);
    cc_fake::connect_reading(rig.folder.path()).unwrap();
    std::fs::copy(at("youtube-read.json"), at("youtube.json")).unwrap();
    assert_eq!(rig.services.check(Service::Youtube).await.unwrap_err().why, Why::TooMuch);
}

/// Goes through Google's page, as a person does.
async fn connect(rig: &Rig) -> Result<(), NotConnected> {
    cc_fake::give_client(rig.folder.path()).unwrap();
    let back = "http://127.0.0.1:9/".to_owned();
    let login = rig.services.begin_connect(Purpose::Read, back).await?;
    let browser = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    let answer = browser.build().unwrap().get(login.address().unwrap()).send().await.unwrap();
    let to = reqwest::Url::parse(answer.headers()["location"].to_str().unwrap()).unwrap();
    let get = |name: &str| to.query_pairs().find(|(key, _)| key == name).unwrap().1.into_owned();
    rig.services.connect(&login, &get("state"), &get("code")).await
}

#[tokio::test]
async fn the_reading_is_connected_beside_the_login_that_publishes() {
    let rig = Rig::new().await;
    let at = |name: &str| rig.folder.path().join(name);
    let before = std::fs::read(at("youtube.json")).unwrap();
    assert_eq!(rig.services.reading.login(), Login::None);
    connect(&rig).await.unwrap();
    assert_eq!(rig.services.reading.login(), Login::Ready);
    let kept = std::fs::read_to_string(at("youtube-read.json")).unwrap();
    assert!(kept.contains("fake-refresh-read"), "{kept}");
    // Another channel may be chosen, although this login works.
    assert!(rig.services.reading.can_connect());
    connect(&rig).await.unwrap();
    assert_eq!(std::fs::read(at("youtube.json")).unwrap(), before);

    std::fs::remove_file(at("youtube-read.json")).unwrap();
    for (mode, why) in [
        (Mode::TooMuch, Why::TooMuch),
        (Mode::Partly, Why::TooLittle),
        (Mode::NoChannel, Why::NoChannel),
    ] {
        rig.fake.behave("youtube-read", mode);
        let Err(NotConnected::Login(trouble)) = connect(&rig).await else { panic!("{mode:?}") };
        assert_eq!(trouble.why, why);
        assert!(!at("youtube-read.json").exists(), "{mode:?}");
    }
}

#[tokio::test]
async fn comments_are_read_with_the_key_alone() {
    let rig = rig().await;
    std::fs::remove_file(rig.folder.path().join("youtube-read.json")).unwrap();
    let Comments::Given(given) = rig.services.reading.comments(VIDEO).await else { panic!() };
    assert_eq!(given.list.len(), 2);
    assert_eq!(given.list[1].text, "<b>Kde</b> nájdem <img src=x> celé video?");
    assert_eq!(given.list[0].link, "https://www.youtube.com/watch?v=video0&lc=Ug-one");
    assert_eq!(given.list[1].replies.len(), 1);
    for (mode, told) in [
        (Mode::Off, Comments::Off),
        (Mode::Quota, Comments::Quota),
        (Mode::BadKey, Comments::BadKey),
        (Mode::Lost, Comments::Silent),
    ] {
        rig.fake.behave("youtube-comments", mode);
        assert_eq!(rig.services.reading.comments(VIDEO).await, told, "{mode:?}");
    }
    rig.fake.behave("youtube-comments", Mode::Good);
    assert_eq!(rig.services.reading.comments("video9").await, Comments::Hidden);
    let key = rig.folder.path().join("youtube-key.json");
    std::fs::write(&key, r#"{"key": "a\nb"}"#).unwrap();
    assert_eq!(rig.services.reading.comments(VIDEO).await, Comments::BadKey);
    std::fs::remove_file(key).unwrap();
    assert_eq!(rig.services.reading.comments(VIDEO).await, Comments::NoKey);
}

/// The owner's condition again: whoever adds a call has to add it here. Everything but Google's
/// address for logins is a GET, so nothing can be written, answered, hidden or deleted.
#[tokio::test]
async fn reading_makes_no_other_calls_than_these() {
    let allowed = BTreeSet::from([
        "POST /google/token",
        "POST /google/tokeninfo",
        "GET /youtube-data/youtube/v3/channels",
        "GET /youtube-data/youtube/v3/videos",
        "GET /youtube-data/youtube/v3/commentThreads",
        "GET /youtube-analytics/v2/reports",
    ]);
    assert!(allowed.iter().all(|call| call.starts_with("GET ") || call.contains("/google/token")));
    let rig = rig().await;
    let before = rig.fake.calls().len();
    for mode in [
        Mode::Good,
        Mode::TooMuch,
        Mode::Partly,
        Mode::LoggedOut,
        Mode::NoScopes,
        Mode::Lost,
        Mode::Refuse,
        Mode::Quota,
        Mode::NotEnabled,
        Mode::OtherChannel,
        Mode::Missing,
        Mode::Private,
        Mode::NoDays,
        Mode::Off,
        Mode::NoChannel,
        Mode::BadKey,
        Mode::Empty,
    ] {
        rig.fake.behave("youtube-read", mode);
        rig.fake.behave("youtube-comments", mode);
        let _ = rig.services.reading.read(&[VIDEO.into()]).await;
        let _ = rig.services.reading.comments(VIDEO).await;
    }
    let calls = rig.fake.calls();
    let made: BTreeSet<&str> = calls[before..].iter().map(String::as_str).collect();
    assert_eq!(made, allowed);
}
