//! The comments of a video that is out, and our answers to them.

use serde::{Deserialize, Serialize};

use crate::stats::Reader;

/// The longest answer that YouTube takes, in letters: the documentation says it for a comment that is
/// changed, <https://developers.google.com/youtube/v3/docs/errors#comments_youtube.comments.update>.
const LONGEST: usize = 10_000;

/// `GET /api/clips/{slug}/comments`. They are read when somebody asks and are kept nowhere.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Talk {
    pub reader: Reader,
    pub comments: Comments,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", content = "what", rename_all = "lowercase")]
pub enum Comments {
    Given(Given),
    /// There is no login for them, or not one that is used.
    NotConnected,
    /// Nobody can write one at this video.
    Off,
    Private,
    /// The service does not show them to this login.
    Hidden,
    /// The questions of this day are used up.
    Quota,
    NotEnabled,
    Silent,
    /// Nobody knows which video it is.
    NoLink,
    /// The video is not on the channel of the login.
    OtherChannel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Given {
    /// The newest first.
    pub list: Vec<Thread>,
    /// There are older ones, which are not here.
    pub is_more: bool,
}

/// A comment with the answers to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub first: Comment,
    /// The oldest first.
    pub replies: Vec<Comment>,
    /// There are more of them, which are not here.
    pub is_more: bool,
    /// The service lets us answer.
    pub can_reply: bool,
    /// An answer of ours that may be out. No other one goes until its end is known, or a person has
    /// looked and decided.
    pub open: Option<Open>,
}

/// An answer whose end is not known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Open {
    /// Of its press; see [`SendReply`].
    pub key: String,
    /// When it was pressed, in UTC.
    pub when: String,
    /// It is still on its way, so there is nothing to look for yet.
    pub is_sending: bool,
    /// For so many seconds nobody can say yet that it is not there: the service may still take it in.
    pub wait: u32,
}

/// The words of a stranger: they are shown as text and never as anything else.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: String,
    /// Opens this very comment at the service.
    pub link: String,
    pub who: String,
    /// It is from the channel of the login.
    pub is_ours: bool,
    pub text: String,
    /// In UTC.
    pub when: String,
    pub likes: Option<i64>,
}

impl Comments {
    /// For the person at the page, when there are none to show.
    #[must_use]
    pub const fn words(&self) -> Option<&'static str> {
        Some(match self {
            Self::Given(Given { list, .. }) if list.is_empty() => {
                "Zatiaľ tu nie je žiadny zverejnený komentár. Tie, ktoré čakajú na schválenie, sú v YouTube Studiu."
            }
            Self::Given(_) => return None,
            Self::NotConnected => "Komentáre ešte nie sú pripojené.",
            Self::Off => "Komentáre sú pri tomto videu na YouTube vypnuté.",
            Self::Private => {
                "Video je na YouTube súkromné, preto pri ňom komentáre nie sú. Zobrazia sa, keď bude verejné."
            }
            Self::Hidden => {
                "YouTube komentáre k tomuto videu neukázal. Video je asi súkromné alebo zmazané."
            }
            Self::Quota => {
                "YouTube dovolí za deň iba určitý počet otázok a ten sa už minul. Komentáre znova ukáže po 9. hodine ráno."
            }
            Self::NotEnabled => {
                "Služba YouTube ešte nie je v Google zapnutá. Musí sa na to pozrieť technik."
            }
            Self::Silent => "YouTube komentáre teraz neposlal. Skúste to o chvíľu znova.",
            Self::NoLink => {
                "Nevieme, ktoré video na YouTube to je, preto sa jeho komentáre nedajú načítať."
            }
            Self::OtherChannel => {
                "Video nie je na pripojenom kanáli, preto jeho komentáre neukazujeme a nedá sa na ne odpovedať."
            }
        })
    }
}

/// `POST /api/clips/{slug}/comments/reply`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendReply {
    /// Made by the page for one press. The same one that comes again sends nothing.
    pub key: String,
    /// The first comment of the thread.
    pub comment: String,
    pub text: String,
}

/// `POST /api/clips/{slug}/comments/looked`: a person has looked whether an answer is there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookedReply {
    /// Of the press.
    pub key: String,
    pub is_there: bool,
}

/// What came of an answer. Also `GET /api/clips/{slug}/comments/reply/{key}`, which only asks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", content = "why", rename_all = "lowercase")]
pub enum Replied {
    /// It is still on its way.
    Sending,
    Sent,
    /// Surely not out, with the reason for the person.
    Refused(String),
    /// It may be out. It is never sent again by itself.
    Unknown,
}

/// What a person has to know then.
pub const UNKNOWN: &str = "Nevieme, či odpoveď vyšla. Pozrite sa na YouTube pod tento komentár. Sami ju znova neposielame.";

/// While an answer is on its way.
pub const SENDING: &str = "Odpoveď sa ešte odosiela. Počkajte chvíľu.";

/// When somebody says too soon that an answer is not there.
pub const TOO_EARLY: &str = "Ešte je skoro. YouTube môže odpoveď zverejniť aj neskôr, preto sa až 10 minút po odoslaní dá potvrdiť, že tam nie je.";

/// When another answer to the same comment is open.
pub const LOOK_FIRST: &str = "Na tento komentár sme už odpoveď poslali a nevieme, či vyšla. Najprv sa pozrite na YouTube a potvrďte, čo ste tam našli.";

/// Why an answer cannot be sent as it is, for the person.
#[must_use]
pub fn reply_problem(text: &str) -> Option<String> {
    let letters = text.trim().chars().count();
    if letters == 0 {
        Some("Napíšte odpoveď.".into())
    } else if letters > LONGEST {
        Some(format!("Odpoveď je pridlhá: má {letters} znakov, povolených je najviac {LONGEST}."))
    } else {
        None
    }
}

/// The same of the whole request. The page makes no such one.
#[must_use]
pub fn sent_reply_problem(reply: &SendReply) -> Option<String> {
    let is_id = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    // An answer to an answer goes to the first comment, whose id has no dot in it.
    let is_right = (8..=64).contains(&reply.key.len())
        && (1..=200).contains(&reply.comment.len())
        && reply.comment.bytes().all(is_id);
    if is_right { reply_problem(&reply.text) } else { Some("Načítajte stránku znova.".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_reason_for_no_comments_has_its_own_words() {
        let none = Given { list: Vec::new(), is_more: false };
        let all = [
            Comments::Given(none),
            Comments::NotConnected,
            Comments::Off,
            Comments::Private,
            Comments::Hidden,
            Comments::Quota,
            Comments::NotEnabled,
            Comments::Silent,
            Comments::NoLink,
            Comments::OtherChannel,
        ];
        let words: std::collections::BTreeSet<_> = all.iter().map(Comments::words).collect();
        assert_eq!(words.len(), all.len());
        assert!(!words.contains(&None));
    }

    /// Those that wait for an approval are not asked for.
    #[test]
    fn no_comment_means_none_that_is_published() {
        let none = Comments::Given(Given { list: Vec::new(), is_more: false });
        let words = none.words().unwrap();
        assert!(words.contains("žiadny zverejnený komentár") && words.contains("YouTube Studiu"));
    }

    #[test]
    fn an_answer_says_something_and_has_an_end() {
        assert!(reply_problem(" \n").is_some());
        assert_eq!(reply_problem(&"č".repeat(10_000)), None);
        assert!(reply_problem(&"č".repeat(10_001)).unwrap().contains("10001"));
    }

    #[test]
    fn only_a_first_comment_is_answered() {
        let reply = |key: &str, comment: &str| {
            let reply = SendReply { key: key.into(), comment: comment.into(), text: "a".into() };
            sent_reply_problem(&reply)
        };
        assert_eq!(reply("12345678", "Ug-a_9"), None);
        for (key, comment) in
            [("1", "Ug"), ("12345678", ""), ("12345678", "Ug.x"), ("12345678", "a,b")]
        {
            assert!(reply(key, comment).is_some(), "{key} {comment}");
        }
    }
}
