//! What the server and the page say to each other, as JSON.

use serde::{Deserialize, Serialize};

use crate::{NoteRefusal, NoteState, Refusal, Service, State, Text};

/// `GET /api/status`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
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

/// A clip on one service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Post {
    pub service: Service,
    pub connection: Connection,
    /// The address of the account where the clip goes.
    pub account: Option<String>,
    pub state: State,
    pub text: Text,
    pub link: Option<String>,
    /// A person said that it is published, and may take it back.
    pub by_hand: bool,
    /// For so many seconds nobody can say yet that it is not there.
    pub wait: u32,
    /// Which press this is about. Whoever decides about it says it back.
    pub attempt: i64,
    /// The service has just answered that it does not know whether the video is there, so a person may
    /// decide.
    pub does_not_know: bool,
    /// The service was asked whether the video is there and has not answered for so long that a
    /// person may decide without it.
    pub is_silent: bool,
    /// What there is to say about the last try, for the person.
    pub note: Option<String>,
    /// What the service itself answered, for whoever mends it.
    pub answer: Option<String>,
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

/// `POST /api/clips/{slug}/{service}/take-back`
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakeBack {
    pub attempt: i64,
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
            Self::Text(words) => words.clone(),
            Self::Server => "Na serveri nastala chyba. Skúste to o chvíľu znova.".into(),
        }
    }
}
