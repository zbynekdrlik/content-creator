//! The numbers of the videos that are out, as the page gets them, and their line for each day.

use std::time::Duration;

use cc_core::api::{Purpose, Returned};
use cc_core::stats::{Login, Seen, Span, Statistics};
use cc_core::{Service, State};
use cc_fake::Mode;
use cc_server::{Count, Door, Store};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::connect::{at_google, come_back};
use crate::rig::{CLIP, FINGERPRINT, PAGE, Rig, proposal, put_clip};

pub fn accounts(rig: &Rig) -> std::path::PathBuf {
    rig.folder.path().join("accounts")
}

/// With a clip that is out on YouTube, and a login that reads.
async fn rig() -> Rig {
    let rig = Rig::new().await;
    put_out(&rig).await;
    cc_fake::connect_reading(&accounts(&rig)).unwrap();
    rig
}

pub async fn put_out(rig: &Rig) {
    rig.press(Service::Youtube, &proposal()).await;
    assert_eq!(rig.result(Service::Youtube).await.state, State::Published);
}

async fn get(rig: &Rig, path: &str) -> Statistics {
    let answer = rig.http.get(format!("{}/api/{path}", rig.base)).send().await.unwrap();
    assert_eq!(answer.status(), StatusCode::OK);
    answer.json().await.unwrap()
}

async fn of_clip(rig: &Rig) -> Statistics {
    get(rig, &format!("clips/{CLIP}/statistics")).await
}

/// How often YouTube was asked for the present numbers.
fn asked(rig: &Rig) -> usize {
    rig.fake.calls().iter().filter(|call| call.contains("youtube-data/youtube/v3/videos")).count()
}

#[tokio::test]
async fn a_clip_has_its_numbers_and_so_has_the_overview() {
    let rig = rig().await;
    let told = of_clip(&rig).await;
    assert_eq!(told.reader.login, Login::Ready);
    assert_eq!(told.reader.channel.as_deref(), Some("Skúšobný kanál"));
    let [clip] = &told.clips[..] else { panic!("{told:?}") };
    let Seen::Counted(counted) = &clip.seen else { panic!("{clip:?}") };
    assert_eq!(Span::Week.numbers(counted, told.last).views, Some(120));
    assert_eq!(Span::All.numbers(counted, told.last).views, Some(1204));
    assert!(clip.read.is_some() && clip.trouble.is_none() && clip.is_there);

    assert_eq!(get(&rig, "statistics").await.clips, told.clips);
    assert_eq!(asked(&rig), 1, "it was read a moment ago");
    // A clip that is not out has none.
    put_clip(rig.folder.path(), "druhy-klip");
    assert!(get(&rig, "clips/druhy-klip/statistics").await.clips.is_empty());
}

#[tokio::test]
async fn who_sees_the_video_is_what_was_read_last() {
    // The upload says "not public", and somebody has made it public at YouTube since.
    let rig = Rig::new().await;
    rig.fake.behave("youtube", Mode::Partly);
    put_out(&rig).await;
    let post = rig.post(Service::Youtube).await;
    assert!(post.is_hidden && post.note.unwrap().contains("nie je verejné"));
    cc_fake::connect_reading(&accounts(&rig)).unwrap();
    of_clip(&rig).await;
    let post = rig.post(Service::Youtube).await;
    assert_eq!((post.is_hidden, post.note, post.state), (false, None, State::Published));

    // The upload says nothing, and YouTube keeps it private.
    let rig = self::rig().await;
    assert!(!rig.post(Service::Youtube).await.is_hidden);
    rig.fake.behave("youtube-read", Mode::Private);
    of_clip(&rig).await;
    let post = rig.post(Service::Youtube).await;
    assert!(post.is_hidden && post.note.unwrap().contains("nie je verejné"));
}

#[tokio::test]
async fn without_a_login_nothing_is_asked() {
    let rig = Rig::new().await;
    put_out(&rig).await;
    let before = rig.fake.calls().len();
    rig.app.begin_reading(Duration::from_millis(20));
    let told = of_clip(&rig).await;
    assert_eq!((told.reader.login, told.reader.can_connect), (Login::None, false));
    assert_eq!(told.clips[0].seen, Seen::NotRead);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(rig.fake.calls().len(), before);
    cc_fake::give_client(&accounts(&rig)).unwrap();
    assert!(of_clip(&rig).await.reader.can_connect);
}

#[tokio::test]
async fn a_video_of_another_channel_or_a_missing_one_has_no_zeros() {
    for (mode, seen) in [
        (Mode::OtherChannel, Seen::OtherChannel("Iný kanál".into())),
        (Mode::Missing, Seen::Missing),
    ] {
        let rig = rig().await;
        rig.fake.behave("youtube-read", mode);
        assert_eq!(of_clip(&rig).await.clips[0].seen, seen);
        // And no line in the database.
        assert!(kept(rig).is_empty(), "{mode:?}");
    }
}

/// The lines of the clip, after the end of the server.
fn kept(rig: Rig) -> Vec<Count> {
    let Rig { folder, .. } = rig;
    let db = folder.path().join("data/content-creator.db");
    // The server of the test holds the lock of the folder, so it is read from a copy.
    let copy = folder.path().join("copy");
    std::fs::create_dir(&copy).unwrap();
    for end in ["", "-wal"] {
        let name = format!("content-creator.db{end}");
        std::fs::copy(db.with_file_name(&name), copy.join(&name)).unwrap();
    }
    Store::open(&copy).unwrap().counts(CLIP, Service::Youtube).unwrap()
}

#[tokio::test]
async fn it_is_read_by_the_clock_and_goes_on_after_every_fault() {
    let rig = rig().await;
    rig.fake.behave("youtube-read", Mode::Lost);
    rig.app.begin_reading(Duration::from_millis(30));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(asked(&rig), 0);
    // A login that was refused is tried again too: it may have come back to life.
    rig.fake.behave("youtube-read", Mode::LoggedOut);
    tokio::time::sleep(Duration::from_millis(200)).await;
    rig.fake.behave("youtube-read", Mode::Good);
    for _ in 0..200 {
        if asked(&rig) > 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(asked(&rig) > 2);
    let lines = kept(rig);
    assert_eq!(lines.len(), 1, "one for a day");
    let numbers = lines[0].numbers;
    // 38 days from 40 to 3 days ago without the one that YouTube leaves out.
    assert_eq!((numbers.views, numbers.shares, numbers.minutes), (Some(1204), Some(37), Some(185)));
    assert!(lines[0].until.is_some() && lines[0].video == "video0");
}

#[tokio::test]
async fn only_a_login_that_was_taken_away_for_long_takes_the_numbers_with_it() {
    let rig = rig().await;
    of_clip(&rig).await;
    let db = rusqlite::Connection::open(rig.folder.path().join("data/content-creator.db")).unwrap();
    let one = |what: &str| db.query_row(what, [], |row| row.get::<_, i64>(0)).unwrap();
    let revoked = || one("SELECT count(*) FROM revoked");
    let counts = || one("SELECT count(*) FROM counts");
    let others = || one("SELECT (SELECT count(*) FROM posts) + (SELECT count(*) FROM audit)");
    let before = others();
    assert_eq!((revoked(), counts()), (0, 1));
    let read = async |mode| {
        rig.fake.behave("youtube-read", mode);
        let made = rig.fake.calls().len();
        rig.app.begin_reading(Duration::from_hours(1));
        while rig.fake.calls().len() == made {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    let long_ago = "UPDATE revoked SET since = since - 28 * 24 * 60 * 60";
    let deletion = async || {
        let told = rig.http.get(format!("{}/api/statistics", rig.base)).send().await.unwrap();
        told.json::<Value>().await.unwrap()["deletion"].clone()
    };
    assert_eq!(deletion().await, Value::Null);
    read(Mode::LoggedOut).await;
    assert_eq!((revoked(), counts()), (1, 1));
    // The page can say when.
    let day = one("SELECT since + 28 * 24 * 60 * 60 FROM revoked");
    let zone = jiff::tz::TimeZone::get("Europe/Bratislava").unwrap();
    let day = jiff::Timestamp::from_second(day).unwrap().to_zoned_datetime(zone).date();
    assert_eq!(deletion().await, json!(day.to_string()));
    db.execute(long_ago, []).unwrap();
    // The login counts, although there are no numbers today.
    read(Mode::Quota).await;
    assert_eq!((revoked(), counts()), (0, 1));
    assert_eq!(deletion().await, Value::Null);
    read(Mode::LoggedOut).await;
    assert_eq!((revoked(), counts()), (1, 1));
    db.execute(long_ago, []).unwrap();
    read(Mode::LoggedOut).await;
    assert_eq!((counts(), others()), (0, before));
    // There is nothing left to warn about.
    assert_eq!(deletion().await, Value::Null);
}

#[tokio::test]
async fn why_there_are_no_numbers_is_told() {
    for (mode, words) in [
        (Mode::Quota, "po 9. hodine ráno"),
        (Mode::NotEnabled, "ešte nie je v Google zapnutá"),
        (Mode::Refuse, "teraz YouTube neposlal"),
    ] {
        let rig = rig().await;
        rig.fake.behave("youtube-read", mode);
        let told = of_clip(&rig).await;
        assert_eq!((told.reader.login, &told.clips[0].seen), (Login::Ready, &Seen::NotRead));
        assert!(told.clips[0].trouble.as_ref().unwrap().contains(words), "{mode:?}");
        // Whoever loads the page again does not ask again at once.
        let before = rig.fake.calls().len();
        of_clip(&rig).await;
        assert_eq!(rig.fake.calls().len(), before, "{mode:?}");
    }
    let rig = rig().await;
    rig.fake.behave("youtube-read", Mode::NoDays);
    let told = of_clip(&rig).await;
    let Seen::Counted(counted) = &told.clips[0].seen else { panic!() };
    assert_eq!((counted.now.views, counted.days.len()), (Some(1204), 0));
    assert!(told.clips[0].trouble.is_some());

    let rig = self::rig().await;
    rig.fake.behave("youtube-read", Mode::TooMuch);
    let Login::Refused(why) = of_clip(&rig).await.reader.login else { panic!() };
    assert!(why.contains("smie viac"), "{why}");
}

#[tokio::test]
async fn a_fault_of_one_clip_is_not_told_of_another() {
    let rig = rig().await;
    put_clip(rig.folder.path(), "druhy-klip");
    let press = json!({ "seen": proposal(), "fingerprint": FINGERPRINT, "seen_note": 0 });
    rig.ask(Method::POST, "/api/clips/druhy-klip/youtube/publish", &press).await;
    let second = async || get(&rig, "clips/druhy-klip/statistics").await;
    while second().await.clips.is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // A new login, so that nothing is known yet.
    std::fs::remove_file(accounts(&rig).join("youtube-read.json")).unwrap();
    cc_fake::connect_reading(&accounts(&rig)).unwrap();
    rig.fake.behave("youtube-read", Mode::Quota);
    assert!(of_clip(&rig).await.clips[0].trouble.is_some());
    rig.fake.behave("youtube-read", Mode::Good);
    let told = second().await;
    assert!(matches!(told.clips[0].seen, Seen::Counted(_)), "{told:?}");
    assert_eq!(told.clips[0].trouble, None);
    // And its good end does not end the fault of the first one, which was not read since.
    let all = get(&rig, "statistics").await;
    let troubles: Vec<_> = all.clips.iter().map(|clip| clip.trouble.is_some()).collect();
    assert_eq!(troubles, [false, true], "{all:?}");
}

#[tokio::test]
async fn a_clip_without_its_folder_stays_in_the_overview() {
    let rig = rig().await;
    std::fs::remove_dir_all(rig.folder.path().join("clips").join(CLIP)).unwrap();
    let told = get(&rig, "statistics").await;
    assert_eq!((&*told.clips[0].title, told.clips[0].is_there), ("Názov", false));
    assert!(matches!(told.clips[0].seen, Seen::Counted(_)));
}

pub async fn begin(rig: &Rig, purpose: Purpose, clip: &str) -> Value {
    let body = json!({ "clip": clip, "purpose": purpose });
    let (status, told) = rig.ask(Method::POST, "/api/connect/youtube", &body).await;
    assert_eq!(status, StatusCode::OK);
    told
}

#[tokio::test]
async fn three_logins_are_connected_side_by_side() {
    let rig = Rig::new().await;
    put_out(&rig).await;
    let at = accounts(&rig);
    cc_fake::give_client(&at).unwrap();
    std::fs::remove_file(at.join("youtube.json")).unwrap();
    // All tries are begun before the first one ends. The state says which is which.
    let mut paths = Vec::new();
    for (purpose, scope) in [
        (Purpose::Publish, "youtube.upload"),
        (Purpose::Read, "youtube.readonly https://www.googleapis.com/auth/yt-analytics.readonly"),
        (Purpose::Comment, "youtube.force-ssl"),
    ] {
        let told = begin(&rig, purpose, CLIP).await;
        let asked = reqwest::Url::parse(told["address"].as_str().unwrap()).unwrap();
        let asked = |name: &str| asked.query_pairs().find(|(key, _)| key == name).unwrap().1;
        assert_eq!(asked("scope"), format!("https://www.googleapis.com/auth/{scope}"));
        assert_eq!(asked("redirect_uri"), format!("{PAGE}/api/connect/youtube/back"));
        paths.push((purpose, at_google(told).await));
    }
    for (purpose, path) in paths.iter().rev() {
        let to = come_back(&rig, path, None).await.to;
        assert_eq!(to, format!("/?{}=connected#/{CLIP}", purpose.key()));
    }
    for (name, login) in [
        ("youtube.json", "fake-refresh-0"),
        ("youtube-read.json", "fake-refresh-read"),
        ("youtube-comments.json", "fake-refresh-comments"),
    ] {
        let kept = std::fs::read_to_string(at.join(name)).unwrap();
        assert!(kept.contains(&format!("\"{login}\"")), "{name}");
    }
    assert_eq!(of_clip(&rig).await.reader.channel.as_deref(), Some("Skúšobný kanál"));

    // From the overview, and with a login that may do too much.
    rig.fake.behave("youtube-read", Mode::TooMuch);
    let path = at_google(begin(&rig, Purpose::Read, "").await).await;
    let to = come_back(&rig, &path, None).await.to;
    assert_eq!(to, format!("/?statistics={}#statistiky", Returned::TooMuch.key()));
}

#[tokio::test]
async fn another_login_does_not_show_what_the_old_one_saw() {
    let rig = rig().await;
    rig.fake.behave("youtube-read", Mode::OtherChannel);
    assert!(matches!(of_clip(&rig).await.clips[0].seen, Seen::OtherChannel(_)));
    rig.fake.behave("youtube-read", Mode::Good);
    cc_fake::give_client(&accounts(&rig)).unwrap();
    let path = at_google(begin(&rig, Purpose::Read, CLIP).await).await;
    assert!(come_back(&rig, &path, None).await.to.contains("connected"));
    assert!(matches!(of_clip(&rig).await.clips[0].seen, Seen::Counted(_)));
}

#[tokio::test]
async fn the_page_of_somebody_else_gets_nothing() {
    let rig = Rig::with(Door::Open("Manažérka".into()), true).await;
    let request = rig.http.get(format!("{}/api/statistics", rig.base));
    let answer = request.header("Origin", "https://other.example").send().await.unwrap();
    assert_eq!(answer.status(), StatusCode::FORBIDDEN);
}
