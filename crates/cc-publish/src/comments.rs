//! The comments of our videos on YouTube, and our answers to them. The permission of this login could
//! also delete and change videos, so the calls are the point here: `commentThreads.list`,
//! `comments.list`, `comments.insert`, and `channels.list` for the name of the channel. A test holds
//! the list. Do not add another one without the owner.
//!
//! Read on 29.12.2026: <https://developers.google.com/youtube/v3/docs/commentThreads>,
//! <https://developers.google.com/youtube/v3/docs/comments/list>,
//! <https://developers.google.com/youtube/v3/docs/comments/insert> and
//! <https://developers.google.com/youtube/v3/docs/errors#comments_youtube.comments.insert>.

use std::time::Duration;

use cc_core::talk::{Comment, Comments, Given, Replied, Thread};
use futures_util::{StreamExt as _, stream};
use serde_json::{Value, json};

use crate::http::send;
use crate::secrets::Secrets;
use crate::session::{Channel, NoAnswer, OwnLogin, Reasons, Session, number};

/// The most that one answer can have.
const AT_ONCE: &str = "100";
/// So many pages of answers to one comment are read.
const PAGES: usize = 5;
/// So many comments are asked for their answers at the same time.
const SIDE_BY_SIDE: usize = 4;

/// So long everything may take together that comes before an answer is sent. After that it is not sent
/// at all: whoever waits for it may have gone.
const BEFORE: Duration = Duration::from_secs(25);
/// So long the answer itself may take. After that nobody knows.
const INSERT: Duration = Duration::from_secs(25);
/// After this the end of an answer is known, whatever it is. Whoever waits has to wait longer.
pub const LONGEST_REPLY: Duration = BEFORE.saturating_add(INSERT);

/// Reads the comments and answers them.
pub struct Commenting(pub(crate) OwnLogin);

/// Why there are no comments.
fn none(why: NoAnswer, reasons: Option<&Reasons>) -> Comments {
    let has = |all: &[&str]| reasons.is_some_and(|reasons| reasons.has(all));
    match why {
        NoAnswer::Over | NoAnswer::TooMuch | NoAnswer::TooLittle | NoAnswer::NoChannel => {
            Comments::NotConnected
        }
        NoAnswer::Quota => Comments::Quota,
        NoAnswer::NotEnabled => Comments::NotEnabled,
        NoAnswer::Silent if has(&["commentsDisabled"]) => Comments::Off,
        NoAnswer::Silent if has(&["videoNotFound", "forbidden"]) => Comments::Hidden,
        NoAnswer::Silent => Comments::Silent,
    }
}

fn comment(video: &str, channel: &Channel, told: &Value) -> Option<Comment> {
    let (id, about) = (told["id"].as_str()?, &told["snippet"]);
    let text = |name: &str| about[name].as_str().unwrap_or_default().to_owned();
    let query = [("v", video), ("lc", id)];
    let link = reqwest::Url::parse_with_params("https://www.youtube.com/watch", query).ok()?;
    Some(Comment {
        id: id.into(),
        link: link.into(),
        who: text("authorDisplayName"),
        is_ours: about["authorChannelId"]["value"] == *channel.id,
        text: text("textDisplay"),
        when: text("publishedAt"),
        likes: number(&about["likeCount"]),
    })
}

fn thread(video: &str, channel: &Channel, told: &Value) -> Option<Thread> {
    let about = &told["snippet"];
    let replies = told["replies"]["comments"].as_array().into_iter().flatten();
    let replies: Vec<Comment> =
        replies.filter_map(|reply| comment(video, channel, reply)).collect();
    let all = number(&about["totalReplyCount"]).unwrap_or(0);
    Some(Thread {
        first: comment(video, channel, &about["topLevelComment"])?,
        is_more: i64::try_from(replies.len()).is_ok_and(|given| given < all),
        replies,
        can_reply: about["canReply"].as_bool().unwrap_or(true),
        unclear: None,
    })
}

/// What a refusal of an answer means. Nothing when it does not say that nothing is out.
fn refusal(status: u16, reasons: &Reasons) -> Option<String> {
    // "The API server failed to process the request": what it did before that nobody knows.
    if !(400..500).contains(&status) || status == 408 || reasons.has(&["processingFailure"]) {
        return None;
    }
    let words = match NoAnswer::from(reasons) {
        NoAnswer::Quota => {
            "YouTube dovolí za deň iba určitý počet otázok a odpovedí a ten sa už minul. Skúste to po 9. hodine ráno."
        }
        NoAnswer::NotEnabled => {
            "Služba YouTube ešte nie je v Google zapnutá. Musí sa na to pozrieť technik."
        }
        _ if reasons.has(&["parentCommentNotFound", "commentNotFound"]) => GONE,
        _ if reasons.has(&["commentTextTooLong"]) => "Odpoveď je pre YouTube pridlhá. Skráťte ju.",
        _ if reasons.has(&["commentTextRequired"]) => "YouTube odpoveď neprijal: je prázdna.",
        _ if reasons.has(&["operationNotSupported", "commentsDisabled"]) => CLOSED,
        _ if reasons.has(&["ineligibleAccount"]) => {
            "Pripojený účet nemôže na YouTube písať komentáre. Musí sa na to pozrieť technik."
        }
        _ if reasons.has(&["rateLimitExceeded"]) || status == 429 => {
            "YouTube prijíma odpovede pomalšie. Skúste to o chvíľu znova."
        }
        _ => "YouTube odpoveď odmietol.",
    };
    Some(words.into())
}

const GONE: &str = "Tento komentár už na YouTube nie je.";
const CLOSED: &str = "Na tento komentár YouTube odpovedať nedovolí.";
const NOT_OURS: &str =
    "Tento komentár nie je pri našom videu na pripojenom kanáli, preto sa odpoveď neposlala.";

impl Session<'_> {
    fn comments_at(&self, what: &str) -> String {
        format!("{}/youtube/v3/{what}", self.tools.settings.youtube_data)
    }

    /// All answers to a comment, the oldest first, and whether there are still more.
    async fn replies(
        &self,
        video: &str,
        channel: &Channel,
        parent: &str,
    ) -> Option<(Vec<Comment>, bool)> {
        let (mut all, mut page) = (Vec::new(), String::new());
        for _ in 0..PAGES {
            let mut query = vec![
                ("part", "snippet"),
                ("parentId", parent),
                ("textFormat", "plainText"),
                ("maxResults", AT_ONCE),
            ];
            if !page.is_empty() {
                query.push(("pageToken", &page));
            }
            let told = self.get(self.comments_at("comments"), &query).await.ok()?;
            let some = told["items"].as_array()?.iter();
            all.extend(some.filter_map(|one| comment(video, channel, one)));
            match told["nextPageToken"].as_str() {
                Some(next) => page = next.into(),
                None => return Some((all, false)),
            }
        }
        Some((all, true))
    }

    async fn threads(&self, video: &str, channel: &Channel) -> Result<Given, Comments> {
        let query = [
            ("part", "snippet,replies"),
            ("videoId", video),
            ("order", "time"),
            ("textFormat", "plainText"),
            ("maxResults", AT_ONCE),
        ];
        let told = self.get(self.comments_at("commentThreads"), &query).await;
        let told = told.map_err(|(why, reasons)| none(why, reasons.as_ref()))?;
        let all = told["items"].as_array().ok_or(Comments::Silent)?;
        if all.iter().any(|one| one["snippet"]["channelId"] != *channel.id) {
            return Err(Comments::OtherChannel);
        }
        let all: Vec<Thread> = all.iter().filter_map(|one| thread(video, channel, one)).collect();
        let whole = stream::iter(all).map(async |mut thread| {
            // When they do not come, those that are here stay, and the page says that it is not all.
            if thread.is_more
                && let Some(all) = self.replies(video, channel, &thread.first.id).await
            {
                (thread.replies, thread.is_more) = all;
            }
            // All of these times are written the same way.
            thread.replies.sort_by(|a, b| a.when.cmp(&b.when));
            thread
        });
        let list = whole.buffered(SIDE_BY_SIDE).collect().await;
        Ok(Given { list, is_more: told["nextPageToken"].is_string() })
    }

    /// Why this comment is not to be answered. Nothing is out then.
    async fn problem(&self, video: &str, channel: &Channel, id: &str) -> Option<String> {
        let query = [("part", "snippet"), ("id", id)];
        let told = match self.get(self.comments_at("commentThreads"), &query).await {
            Ok(told) => told,
            Err((_, Some(reasons))) if reasons.has(&["commentThreadNotFound"]) => {
                return Some(GONE.into());
            }
            Err((why, _)) => return Some(not_sent(why)),
        };
        let Some(all) = told["items"].as_array() else { return Some(not_sent(NoAnswer::Silent)) };
        let Some(thread) = all.iter().find(|one| one["id"] == *id) else {
            return Some(GONE.into());
        };
        let about = &thread["snippet"];
        if about["channelId"] != *channel.id || about["videoId"] != *video {
            return Some(NOT_OURS.into());
        }
        (about["canReply"] == false).then(|| CLOSED.into())
    }
}

/// Something went wrong before the answer was sent at all.
fn not_sent(why: NoAnswer) -> String {
    match why {
        NoAnswer::Silent => {
            "YouTube teraz neodpovedá, preto sa odpoveď ani neposlala. Skúste to o chvíľu znova."
                .into()
        }
        why => format!("Odpoveď sa neposlala. {}", why.words(cc_core::api::Purpose::Comment)),
    }
}

impl Commenting {
    /// How it stands with the login, the same as for the numbers.
    #[must_use]
    pub fn login(&self) -> cc_core::stats::Login {
        self.0.login()
    }

    #[must_use]
    pub fn can_connect(&self) -> bool {
        self.0.can_connect()
    }

    /// The newest comments of a video with their answers, and the name of our channel, once it is
    /// known. Whatever they say goes to nobody but the caller.
    pub async fn of(&self, video: &str) -> (Option<String>, Comments) {
        let secrets = Secrets::default();
        let (session, channel) = match self.0.open(&secrets).await {
            Ok(open) => open,
            Err(why) => return (None, none(why, None)),
        };
        let given = session.threads(video, &channel).await;
        (Some(channel.title), given.map_or_else(|none| none, Comments::Given))
    }

    /// Answers a comment under the name of our channel, once, and never tries again: whoever does not
    /// know whether it is out has to look.
    ///
    /// Only an answer of YouTube that says so, or trouble before the answer was sent, is a refusal.
    /// The second value is the id of the answer, for the audit.
    pub async fn reply(&self, video: &str, id: &str, text: &str) -> (Replied, Option<String>) {
        let secrets = Secrets::default();
        let before = async {
            let (session, channel) = self.0.open(&secrets).await.map_err(not_sent)?;
            match session.problem(video, &channel, id).await {
                Some(problem) => Err(problem),
                None => Ok(session),
            }
        };
        let before = tokio::time::timeout(BEFORE, before).await;
        let session = match before.unwrap_or_else(|_| Err(not_sent(NoAnswer::Silent))) {
            Ok(session) => session,
            Err(why) => return (Replied::Refused(why), None),
        };
        let request = session
            .tools
            .http
            .post(session.comments_at("comments"))
            .query(&[("part", "snippet")])
            .bearer_auth(&session.token)
            .json(&json!({ "snippet": { "parentId": id, "textOriginal": text } }));
        match send(request, INSERT).await {
            Ok(answer) if answer.is_good() => match answer.json()["id"].as_str() {
                Some(id) => (Replied::Sent, Some(id.into())),
                None => (Replied::Unknown, None),
            },
            Ok(answer) => {
                let (status, reasons) = (answer.status(), Reasons::of(&answer));
                // Not the answer itself: it may repeat what the person has written.
                tracing::warn!(status, %reasons, "YouTube has not taken an answer to a comment");
                (refusal(status, &reasons).map_or(Replied::Unknown, Replied::Refused), None)
            }
            Err(trouble) => {
                session.log(&trouble.answer);
                (Replied::Unknown, None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Answer;

    fn ours() -> Channel {
        Channel { id: "ours".into(), title: "x".into() }
    }

    #[test]
    fn a_comment_has_a_link_that_opens_it() {
        let told = json!({ "id": "Ug&x.1", "snippet": { "authorDisplayName": "@a", "likeCount": 2,
            "textDisplay": "<b>x</b>", "authorChannelId": { "value": "ours" } } });
        let one = comment("vid", &ours(), &told).unwrap();
        assert_eq!(one.link, "https://www.youtube.com/watch?v=vid&lc=Ug%26x.1");
        assert_eq!((&*one.text, one.likes, one.is_ours), ("<b>x</b>", Some(2), true));
    }

    #[test]
    fn a_thread_says_when_it_is_not_whole() {
        let told = |all: u32| {
            json!({ "snippet": { "topLevelComment": { "id": "a" }, "totalReplyCount": all },
                "replies": { "comments": [{ "id": "a.1" }] } })
        };
        assert!(!thread("v", &ours(), &told(1)).unwrap().is_more);
        assert!(thread("v", &ours(), &told(2)).unwrap().is_more);
        assert!(thread("v", &ours(), &json!({})).is_none());
    }

    #[test]
    fn only_a_clear_refusal_says_that_nothing_is_out() {
        let of = |status, reason: &str| {
            let body = json!({ "error": { "errors": [{ "reason": reason }] } }).to_string();
            refusal(status, &Reasons::of(&Answer::for_test(status, &[], &body)))
        };
        for (status, reason) in [(500, "backendError"), (503, "x"), (408, "x"), (302, "x")] {
            assert_eq!(of(status, reason), None, "{status}");
        }
        assert_eq!(of(400, "processingFailure"), None);
        assert_eq!(of(404, "parentCommentNotFound").as_deref(), Some(GONE));
        assert_eq!(of(400, "operationNotSupported").as_deref(), Some(CLOSED));
        assert!(of(403, "quotaExceeded").unwrap().contains("9. hodine"));
        assert_eq!(of(403, "forbidden").as_deref(), Some("YouTube odpoveď odmietol."));
    }

    #[test]
    fn no_comments_for_another_reason_each() {
        let of = |reason: &str| {
            let body = json!({ "error": { "errors": [{ "reason": reason }] } }).to_string();
            let reasons = Reasons::of(&Answer::for_test(403, &[], &body));
            none(NoAnswer::from(&reasons), Some(&reasons))
        };
        assert_eq!(of("commentsDisabled"), Comments::Off);
        assert_eq!(of("videoNotFound"), Comments::Hidden);
        assert_eq!(of("quotaExceeded"), Comments::Quota);
        assert_eq!(of("backendError"), Comments::Silent);
        assert_eq!(none(NoAnswer::Over, None), Comments::NotConnected);
    }
}
