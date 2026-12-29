//! The comments on YouTube and our answers.

use std::collections::BTreeSet;

use cc_core::Service;
use cc_core::api::Purpose;
use cc_core::stats::Login;
use cc_core::talk::{Comments, Given, Replied};
use cc_fake::{Mode, Reply};
use cc_publish::{NotConnected, Why};

use crate::Rig;
use crate::reading::connect;

const VIDEO: &str = "video0";
const FIRST: &str = "Ug-one-video0";
const SECOND: &str = "Ug-two-video0";

/// With a video that is out and the login for the comments.
async fn rig() -> Rig {
    let rig = Rig::new().await;
    rig.press(Service::Youtube).await.unwrap();
    cc_fake::connect_comments(rig.folder.path()).unwrap();
    rig
}

async fn given(rig: &Rig) -> Given {
    let (channel, comments) = rig.services.commenting.of(VIDEO).await;
    assert_eq!(channel.as_deref(), Some("Skúšobný kanál"));
    let Comments::Given(given) = comments else { panic!("{comments:?}") };
    given
}

async fn reply(rig: &Rig, to: &str) -> Replied {
    rig.services.commenting.reply(VIDEO, to, "Ďakujeme & <3").await.0
}

#[tokio::test]
async fn a_comment_comes_with_all_its_answers() {
    let rig = rig().await;
    let all = given(&rig).await;
    assert_eq!(all.list[0].first.text, "Toto mi pomohlo.\nĎakujem!");
    let second = &all.list[1];
    assert_eq!(second.first.text, "<b>Kde</b> nájdem <img src=x> celé video?");
    assert_eq!(second.first.link, "https://www.youtube.com/watch?v=video0&lc=Ug-two-video0");
    // One came with the comment, the others from two pages.
    let texts: Vec<_> = second.replies.iter().map(|reply| &*reply.text).collect();
    assert_eq!(texts, ["Je na kanáli 0.", "Je na kanáli 1.", "Je na kanáli 2."]);
    assert!(!second.is_more && second.can_reply && !second.replies[0].is_ours);
}

#[tokio::test]
async fn an_answer_goes_out_once_and_under_our_name() {
    let rig = rig().await;
    assert_eq!(reply(&rig, FIRST).await, Replied::Sent);
    let out = Reply { parent: FIRST.into(), text: "Ďakujeme & <3".into() };
    assert_eq!(rig.fake.replies(), [out]);
    let answers = given(&rig).await.list.remove(0).replies;
    assert!(answers.len() == 1 && answers[0].is_ours);
}

#[tokio::test]
async fn what_is_not_clear_is_unknown_and_is_not_sent_again() {
    for mode in [Mode::LostButTold, Mode::ErrorButOut] {
        let rig = rig().await;
        rig.fake.behave("youtube-comments", mode);
        assert_eq!(reply(&rig, FIRST).await, Replied::Unknown, "{mode:?}");
        assert_eq!(rig.fake.replies().len(), 1, "{mode:?}");
    }
}

#[tokio::test]
async fn a_clear_refusal_has_its_reason_and_nothing_is_out() {
    for (mode, to, words) in [
        (Mode::Refuse, FIRST, "YouTube odpoveď odmietol."),
        (Mode::Partly, FIRST, "odpovedať nedovolí"),
        (Mode::OtherChannel, FIRST, "na pripojenom kanáli"),
        (Mode::Good, "Ug-three-video0", "už na YouTube nie je"),
        (Mode::Quota, FIRST, "Odpoveď sa neposlala."),
        // Before the answer was sent at all.
        (Mode::Lost, FIRST, "sa odpoveď ani neposlala"),
        (Mode::LoggedOut, FIRST, "vypršalo"),
        (Mode::TooMuch, FIRST, "smie viac"),
    ] {
        let rig = rig().await;
        rig.fake.behave("youtube-comments", mode);
        let Replied::Refused(why) = reply(&rig, to).await else { panic!("{mode:?}") };
        assert!(why.contains(words), "{mode:?}: {why}");
        assert!(rig.fake.replies().is_empty(), "{mode:?}");
    }
}

#[tokio::test]
async fn a_comment_of_another_video_is_not_answered() {
    let rig = rig().await;
    rig.press(Service::Youtube).await.unwrap();
    let Replied::Refused(why) = reply(&rig, "Ug-one-video1").await else { panic!() };
    assert!(why.contains("nie je pri našom videu"), "{why}");
    assert!(rig.fake.replies().is_empty());
}

#[tokio::test]
async fn each_reason_for_no_comments_is_told() {
    let rig = rig().await;
    for (mode, told) in [
        (Mode::Off, Comments::Off),
        (Mode::Quota, Comments::Quota),
        (Mode::Missing, Comments::Hidden),
        (Mode::Lost, Comments::Silent),
        (Mode::OtherChannel, Comments::OtherChannel),
        (Mode::TooMuch, Comments::NotConnected),
    ] {
        rig.fake.behave("youtube-comments", mode);
        assert_eq!(rig.services.commenting.of(VIDEO).await.1, told, "{mode:?}");
    }
    let Login::Refused(why) = rig.services.commenting.login() else { panic!() };
    assert!(why.contains("smie viac"), "{why}");
    rig.fake.behave("youtube-comments", Mode::Empty);
    assert!(given(&rig).await.list.is_empty());
}

#[tokio::test]
async fn the_login_for_comments_has_its_own_file_and_is_never_wider() {
    let rig = Rig::new().await;
    let at = |name: &str| rig.folder.path().join(name);
    let before = std::fs::read(at("youtube.json")).unwrap();
    for (mode, why) in [
        (Mode::TooMuch, Why::TooMuch),
        (Mode::NotAll, Why::TooMuch),
        (Mode::NoChannel, Why::NoChannel),
    ] {
        rig.fake.behave("youtube-comments", mode);
        let Err(NotConnected::Login(trouble)) = connect(&rig, Purpose::Comment).await else {
            panic!("{mode:?}")
        };
        assert_eq!(trouble.why, why, "{mode:?}");
        assert!(!at("youtube-comments.json").exists(), "{mode:?}");
    }
    rig.fake.behave("youtube-comments", Mode::Good);
    connect(&rig, Purpose::Comment).await.unwrap();
    assert_eq!(rig.services.commenting.login(), Login::Ready);
    assert_eq!(std::fs::read(at("youtube.json")).unwrap(), before);
    assert!(!at("youtube-read.json").exists());
    // And the login itself does nothing in the place of another one.
    for other in ["youtube.json", "youtube-read.json"] {
        std::fs::copy(at("youtube-comments.json"), at(other)).unwrap();
    }
    assert_eq!(rig.services.check(Service::Youtube).await.unwrap_err().why, Why::TooMuch);
    let why = rig.services.reading.read(&[VIDEO.into()]).await.unwrap_err();
    assert_eq!(why, cc_publish::NoAnswer::TooMuch);
}

/// The owner has allowed a permission that could delete and change videos, for these calls alone.
/// Whoever adds one has to ask him first.
#[tokio::test]
async fn comments_make_no_other_calls_than_these() {
    let allowed = BTreeSet::from([
        "POST /google/token",
        "POST /google/tokeninfo",
        "GET /youtube-data/youtube/v3/channels",
        "GET /youtube-data/youtube/v3/commentThreads",
        "GET /youtube-data/youtube/v3/comments",
        "POST /youtube-data/youtube/v3/comments",
    ]);
    let rig = rig().await;
    let before = rig.fake.calls().len();
    for mode in [
        Mode::Good,
        Mode::TooMuch,
        Mode::NotAll,
        Mode::LoggedOut,
        Mode::NoScopes,
        Mode::Lost,
        Mode::LostButTold,
        Mode::ErrorButOut,
        Mode::Refuse,
        Mode::Partly,
        Mode::Quota,
        Mode::OtherChannel,
        Mode::Missing,
        Mode::Off,
        Mode::NoChannel,
        Mode::Empty,
    ] {
        rig.fake.behave("youtube-comments", mode);
        let _ = rig.services.commenting.of(VIDEO).await;
        for to in [FIRST, SECOND, "Ug-three-video0"] {
            let _ = reply(&rig, to).await;
        }
    }
    let calls = rig.fake.calls();
    let made: BTreeSet<&str> = calls[before..].iter().map(String::as_str).collect();
    assert_eq!(made, allowed);
}
