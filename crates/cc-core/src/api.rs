//! What the server and the page say to each other, as JSON.

use jiff::civil::DateTime;
use serde::{Deserialize, Serialize};

use crate::plan::{PlanState, Stop};
use crate::{NoteRefusal, NoteState, Refusal, Service, State, Text};

/// `GET /api/status`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
}

/// `GET /api/notifications`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotifyKey {
    /// The public half of the server's key, as a browser wants it.
    pub key: String,
}

/// `POST /api/notifications/off`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotifyOff {
    /// The address of the device.
    pub endpoint: String,
}

/// `GET /api/clips`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clips {
    /// Who is at the page.
    pub who: String,
    pub clips: Vec<Clip>,
}

/// One clip; also `GET /api/clips/{slug}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clip {
    pub slug: String,
    pub title: String,
    /// Of the video as it is now. Nothing when it cannot be read.
    pub fingerprint: Option<String>,
    /// `clip.json` is not there or cannot be read. Such a clip has only the posts whose result is
    /// still open.
    pub is_broken: bool,
    /// A person has brought it, and nothing of it is out or on its way: it can be thrown away.
    pub can_discard: bool,
    /// The folder is not there any more; the clip stays until its results are known.
    pub is_gone: bool,
    pub posts: Vec<Post>,
    /// The newest first.
    pub notes: Vec<Note>,
}

/// What a person wants changed at a clip. Also a line of `cc-server notes`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: i64,
    pub clip: String,
    pub state: NoteState,
    /// The place in the video that it is about.
    pub seconds: Option<u32>,
    pub text: String,
    pub who: String,
    /// When it was sent, in UTC.
    pub when: String,
    /// Of the video that it is about.
    pub fingerprint: Option<String>,
    /// For the person who wrote it.
    pub answer: Option<String>,
    /// See [`SendNote`].
    pub key: String,
    /// When this clip goes out by itself, in UTC: the earliest of the plans that wait.
    #[serde(default)]
    pub plan: Option<String>,
}

/// `POST /api/clips/{slug}/notes`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendNote {
    /// The page makes a new one for every note and repeats it when it sends the same note again, so
    /// that a note whose answer got lost is not there twice.
    pub key: String,
    pub text: String,
    pub seconds: Option<u32>,
    pub fingerprint: Option<String>,
}

/// `POST /notes/{id}/answer` of the socket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerNote {
    pub text: String,
}

/// How it stands with the account of a service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", content = "why", rename_all = "lowercase")]
pub enum Connection {
    None,
    Ready,
    /// The login is there and is not used, with the reason for the person.
    Refused(String),
    /// We do not publish there; the person does.
    ByHand,
}

/// Who sees a video when it is out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    #[default]
    Public,
    /// Whoever has the link.
    Unlisted,
    Private,
}

/// A clip on one service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Post {
    pub service: Service,
    pub connection: Connection,
    /// The account can be connected on the page: there is none, or its login is not to be used.
    pub can_connect: bool,
    /// Of a video that goes out now.
    pub visibility: Visibility,
    /// The service tells everybody that a model has made pictures of the video.
    pub is_marked_as_ai: bool,
    /// The address of the account where the clip goes.
    pub account: Option<String>,
    pub state: State,
    pub text: Text,
    pub link: Option<String>,
    /// It is out, and the public does not see it.
    pub is_hidden: bool,
    /// A person said that it is published, and may take it back.
    pub by_hand: bool,
    /// For so many seconds nobody can say yet that it is not there.
    pub wait: u32,
    /// Which press this is about. Whoever decides about it says it back.
    pub attempt: i64,
    /// The service has just answered that it does not know whether the video is there, so a person may
    /// decide.
    pub does_not_know: bool,
    /// The service says that it still works on the video, so nobody can say that it is not there.
    #[serde(default)]
    pub is_working: bool,
    /// The service was asked whether the video is there and has not answered for so long that a
    /// person may decide without it.
    pub is_silent: bool,
    /// What there is to say about the last try, for the person.
    pub note: Option<String>,
    /// What the service itself answered, for whoever mends it.
    pub answer: Option<String>,
    /// The one that waits, or that the last try or its failing was about.
    pub plan: Option<Plan>,
}

/// When a post goes out by itself. Every time is that of the wall in Bratislava, wherever the person
/// is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// A moved plan has another one. Whoever moves or cancels says it back.
    pub number: i64,
    pub at: DateTime,
    /// Who has chosen this time.
    pub who: String,
    pub state: PlanState,
    /// In words: why nothing went out, or nothing would if the time were now.
    pub why: Option<String>,
    /// The same while the plan waits.
    pub stop: Option<Stop>,
    /// The time has come.
    pub is_due: bool,
    /// After so many seconds a plan that waits with nothing against it has to be asked for anew.
    pub good_for: u32,
    /// When it has begun, if that was late.
    pub late: Option<DateTime>,
}

/// `POST /api/clips/{slug}/{service}/plan`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MakePlan {
    /// As in [`Press`]: only what the person has seen goes out.
    pub seen: Text,
    pub fingerprint: String,
    pub at: DateTime,
    /// Who will see the video, as the page has said it.
    pub visibility: Visibility,
    /// As in [`Press`].
    pub seen_note: i64,
    /// As in [`Press`].
    #[serde(default)]
    pub knows_others: bool,
}

/// `POST /api/clips/{slug}/{service}/plan/move`
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovePlan {
    pub plan: i64,
    pub at: DateTime,
    /// As in [`Press`]. It does not make the plan newer than the note.
    pub seen_note: i64,
}

/// `POST /api/clips/{slug}/{service}/plan/cancel`
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelPlan {
    pub plan: i64,
}

/// `PUT /api/clips/{slug}/{service}`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Save {
    /// The text the change began from: nobody overwrites what somebody else saved meanwhile.
    pub seen: Text,
    pub text: Text,
}

/// `POST /api/clips/{slug}/{service}/publish`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Press {
    /// The text on the page. Only what the person has seen goes out.
    pub seen: Text,
    /// Of the video that the person has watched.
    pub fingerprint: String,
    /// The id of the newest note of the clip on the page, or 0. Over an open one that is newer nothing
    /// is published, planned or moved: the person has not read it. This has no default, so that
    /// silence is never taken for "seen".
    pub seen_note: i64,
    /// The person was asked whether the clip is there already by another way, or there was nothing to
    /// ask about. Silence, as from a page that was opened long ago, is taken for no.
    #[serde(default)]
    pub knows_others: bool,
}

/// `POST /api/clips/{slug}/{service}/looked`
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Looked {
    pub is_there: bool,
    /// The one that the person was shown.
    pub attempt: i64,
    /// The person was told that the service does not answer.
    #[serde(default)]
    pub is_silent: bool,
}

/// `POST /api/uploads`: a person brings a video of their own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeginUpload {
    pub title: String,
    /// The one text that every service begins with.
    pub text: String,
    /// A model has made pictures of it.
    pub made_with_ai: bool,
    /// Of the file, in bytes.
    pub size: u64,
}

/// How far an upload is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upload {
    pub id: String,
    /// So many bytes are there while they come, and the next part begins with this one.
    pub there: u64,
    pub stage: Stage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    /// The bytes.
    Coming,
    /// Every byte is there, and it is made into a clip.
    Working,
    /// The slug of the clip.
    Done(String),
    /// Why it did not become one, in words.
    Failed(String),
}

/// `GET /api/clips/{slug}/{service}/others`: a list of the last videos on the account that did not go
/// out through this page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Other {
    pub text: String,
    /// On the wall in Bratislava.
    pub at: Option<DateTime>,
    /// Empty when TikTok has not given it.
    pub link: String,
    pub picture: Option<String>,
}

/// `POST /api/clips/{slug}/{service}/already`: the clip is out by another way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Already {
    /// The one that the person was shown.
    pub attempt: i64,
}

/// `POST /api/clips/{slug}/{service}/take-back`
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakeBack {
    pub attempt: i64,
}

/// What a login to YouTube is for. Each has its own, with its own permissions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Purpose {
    #[default]
    Publish,
    /// Only the numbers of the videos.
    Read,
    /// The comments and the answers to them.
    Comment,
}

impl Purpose {
    /// The name in the address with which the person comes back.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Publish => "youtube",
            Self::Read => "statistics",
            Self::Comment => "comments",
        }
    }
}

/// `POST /api/connect/youtube`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connect {
    /// The clip whose page the person comes back to. Empty at the page with all numbers.
    pub clip: String,
    #[serde(default)]
    pub purpose: Purpose,
}

/// Where the person says yes, at the service itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Consent {
    pub address: String,
}

/// The address of the page with the numbers of all clips. That of a clip begins with `#/`.
pub const OVERVIEW: &str = "#statistiky";

/// What came of a try to connect YouTube. The server leads the person back to the page with its key
/// in the address, as `?youtube=<key>`; the names are those of [`Purpose::key`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Returned {
    Connected,
    /// The person has said no.
    Denied,
    /// The try is over, was used already, or is of somebody else.
    NoTry,
    /// The account was connected meanwhile and works.
    Already,
    TooMuch,
    TooLittle,
    /// The Google account has no channel.
    NoChannel,
    /// Google has not given a login.
    Failed,
    /// The login could not be written down.
    NotKept,
}

impl Returned {
    pub const ALL: [Self; 9] = [
        Self::Connected,
        Self::Denied,
        Self::NoTry,
        Self::Already,
        Self::TooMuch,
        Self::TooLittle,
        Self::NoChannel,
        Self::Failed,
        Self::NotKept,
    ];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Connected => "connected",
            Self::Denied => "denied",
            Self::NoTry => "no-try",
            Self::Already => "already",
            Self::TooMuch => "too-much",
            Self::TooLittle => "too-little",
            Self::NoChannel => "no-channel",
            Self::Failed => "failed",
            Self::NotKept => "not-kept",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.key() == key)
    }

    /// Whether the account is connected now.
    #[must_use]
    pub const fn is_good(self) -> bool {
        matches!(self, Self::Connected | Self::Already)
    }

    /// For the person at the page.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Connected => {
                "YouTube je pripojený. Po prvom videu si v YouTube Studiu overte, či je na správnom kanáli. Ak nie je, napíšte to do pripomienky pod videom."
            }
            Self::Denied => {
                "YouTube nie je pripojený: na stránke Google ste nahrávanie nepovolili. Môžete to skúsiť znova."
            }
            Self::NoTry => {
                "Toto pripojenie už neplatí: trvalo dlhšie ako 15 minút, už sa použilo, začalo sa novšie alebo ho začal niekto iný. Ak YouTube ešte nie je pripojený, stlačte „Pripojiť YouTube“ znova."
            }
            Self::Already => "YouTube už je pripojený a funguje, preto sa nič nezmenilo.",
            Self::TooMuch => {
                "YouTube nie je pripojený: povolenie by dovolilo viac než len nahrávať videá, preto sme ho neprijali. Skúste to znova a povoľte iba nahrávanie."
            }
            Self::TooLittle => {
                "YouTube nie je pripojený: chýba povolenie nahrávať videá. Skúste to znova a povoľte ho."
            }
            Self::NoChannel => {
                "YouTube nie je pripojený: vybraný účet Google nemá na YouTube kanál. Skúste to znova a vyberte ten, ktorý kanál má."
            }
            Self::Failed => {
                "YouTube nie je pripojený: Google pripojenie nedokončil. Skúste to o chvíľu znova."
            }
            Self::NotKept => {
                "YouTube nie je pripojený: prihlásenie sa na serveri nepodarilo uložiť. Musí sa na to pozrieť technik."
            }
        }
    }
}

impl Returned {
    /// The same about any of the logins.
    #[must_use]
    pub fn words_of(self, purpose: Purpose) -> String {
        let (what, wanted, key) = match purpose {
            Purpose::Publish => return self.words().into(),
            Purpose::Read => ("Štatistiky", "obe povolenia", "Pripojiť štatistiky"),
            Purpose::Comment => ("Komentáre", "povolenie", "Pripojiť komentáre"),
        };
        let why = match self {
            Self::Connected | Self::Already => {
                return format!(
                    "{what} sú pripojené. Pri videu je napísané, ku ktorému kanálu. Overte si, či je to ten správny."
                );
            }
            Self::NoTry => {
                return format!(
                    "Toto pripojenie už neplatí: trvalo dlhšie ako 15 minút, už sa použilo, začalo sa novšie alebo ho začal niekto iný. Ak ešte nie je hotové, stlačte „{key}“ znova."
                );
            }
            Self::Denied => "na stránke Google ste to nepovolili. Môžete to skúsiť znova.".into(),
            Self::TooMuch => {
                "povolenie by dovolilo viac, než treba, preto sme ho neprijali. Skúste to znova.".into()
            }
            Self::TooLittle => {
                format!("niečo ste nepovolili. Skúste to znova a na stránke Google zaškrtnite {wanted}.")
            }
            Self::NoChannel => {
                "vybraný účet Google nemá na YouTube kanál. Skúste to znova a vyberte ten, ktorý kanál má.".into()
            }
            Self::Failed => "Google pripojenie nedokončil. Skúste to o chvíľu znova.".into(),
            Self::NotKept => {
                "prihlásenie sa na serveri nepodarilo uložiť. Musí sa na to pozrieť technik.".into()
            }
        };
        format!("{what} nie sú pripojené: {why}")
    }
}

/// Why the server did not do it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", content = "what", rename_all = "lowercase")]
pub enum Error {
    /// Without a valid login.
    Login,
    NotFound,
    State(Refusal),
    Note(NoteRefusal),
    /// Somebody saved another text meanwhile.
    Changed,
    /// Another video lies in the place of the one that was watched.
    VideoChanged,
    NotConnected,
    /// The account works, and nobody replaces such a one from the page.
    AlreadyConnected,
    /// The service has not said yet whether the video is there; it is being asked.
    Busy,
    /// It has not answered for long, and the person has to know that before deciding.
    Silent,
    /// The text breaks a rule of the service.
    Text(String),
    Server,
}

impl Error {
    /// For the person at the page.
    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::Login => "Prihlásenie vypršalo. Načítajte stránku znova.".into(),
            Self::NotFound => "Tento klip už na serveri nie je.".into(),
            Self::State(Refusal::AlreadyPublishing) => "Klip sa už zverejňuje.".into(),
            Self::State(Refusal::AlreadyPublished) => "Klip je už zverejnený.".into(),
            Self::State(Refusal::LookFirst) => {
                "Najprv sa pozrite na účet, či tam klip už nie je.".into()
            }
            Self::State(Refusal::TooEarly) => {
                "Ešte je skoro. Službe môže spracovanie videa trvať až 30 minút, potom sa pozrite znova.".into()
            }
            Self::State(Refusal::OldAttempt) => {
                "Medzitým sa klip zverejňoval znova. Pozrite si, ako je na tom teraz.".into()
            }
            Self::State(Refusal::NothingToConfirm) => "Stav klipu sa medzitým zmenil.".into(),
            Self::State(Refusal::Planned) => "Klip je naplánovaný. Najprv zrušte plán.".into(),
            Self::State(Refusal::OpenNote) => Stop::Note.words(),
            Self::State(Refusal::UnseenNote) => {
                "Medzitým pribudla pripomienka. Prečítajte si ju a rozhodnite sa znova.".into()
            }
            Self::State(Refusal::TooMany) => {
                "Za posledných 24 hodín sa sem už zverejňovalo 5-krát. Z bezpečnosti sa ďalšie video odošle až neskôr.".into()
            }
            Self::State(Refusal::InUse) => {
                "Klip sa už niekde zverejnil alebo je naplánovaný, preto sa nedá zahodiť.".into()
            }
            Self::State(Refusal::OldPlan) => {
                "Tento plán už neplatí, medzitým sa zmenil. Pozrite si, ako je na tom teraz.".into()
            }
            Self::Note(NoteRefusal::NoSuchNote) => "Takáto pripomienka tu nie je.".into(),
            Self::Note(NoteRefusal::AlreadyTaken) => "Na pripomienke sa už pracuje.".into(),
            Self::Note(NoteRefusal::AlreadyDone) => "Pripomienka je už vybavená.".into(),
            Self::Changed => {
                "Text medzitým zmenil niekto iný. Skopírujte si svoje zmeny a načítajte stránku znova."
                    .into()
            }
            Self::VideoChanged => {
                "Video sa medzitým zmenilo. Nič sa nezverejnilo. Pozrite si nové video a potom ho zverejnite."
                    .into()
            }
            Self::Busy => {
                "Služba ešte neodpovedala, či tam video je. Pýtame sa jej ďalej, skúste to o pár minút znova.".into()
            }
            Self::Silent => {
                "Služba neodpovedá, či tam video je. Pozrite sa na účet ešte raz a potom rozhodnite.".into()
            }
            Self::NotConnected => "Účet nie je pripojený.".into(),
            Self::AlreadyConnected => "Účet už je pripojený a funguje.".into(),
            Self::Text(words) => words.clone(),
            Self::Server => "Na serveri nastala chyba. Skúste to o chvíľu znova.".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_came_of_a_try_finds_its_way_through_an_address() {
        for one in Returned::ALL {
            assert_eq!(Returned::from_key(one.key()), Some(one));
            // Only one that is connected is called so.
            assert_eq!(one.words().contains("nie je pripojený"), !one.is_good(), "{one:?}");
            assert_eq!(one.words_of(Purpose::Publish), one.words());
            for purpose in [Purpose::Read, Purpose::Comment] {
                let told = one.words_of(purpose);
                assert_eq!(told.contains("sú pripojené."), one.is_good(), "{told}");
            }
        }
        assert_eq!(Returned::from_key("else"), None);
    }
}
