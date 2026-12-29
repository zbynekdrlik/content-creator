use serde::{Deserialize, Serialize};

use crate::api::{Note, SendNote};
use crate::rules::{Count, Problem};

/// How far it is with a note that a person has written at a clip.
///
/// ```text
/// Sent ──take──> Taken ──answer──> Done
///   └─────────────answer────────────^
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteState {
    Sent,
    /// Somebody works on it.
    Taken,
    /// Answered.
    Done,
}

/// Why something is not done with a note.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteRefusal {
    NoSuchNote,
    AlreadyTaken,
    AlreadyDone,
}

impl NoteState {
    pub const ALL: [Self; 3] = [Self::Sent, Self::Taken, Self::Done];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Taken => "taken",
            Self::Done => "done",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.key() == key)
    }

    /// Whether there is still something to do.
    #[must_use]
    pub const fn is_open(self) -> bool {
        !matches!(self, Self::Done)
    }

    /// Somebody begins to work on it, and nobody else does then.
    ///
    /// # Errors
    /// When somebody has begun already.
    pub const fn take(self) -> Result<Self, NoteRefusal> {
        match self {
            Self::Sent => Ok(Self::Taken),
            Self::Taken => Err(NoteRefusal::AlreadyTaken),
            Self::Done => Err(NoteRefusal::AlreadyDone),
        }
    }

    /// # Errors
    /// When it is answered already.
    pub const fn answer(self) -> Result<Self, NoteRefusal> {
        match self {
            Self::Sent | Self::Taken => Ok(Self::Done),
            Self::Done => Err(NoteRefusal::AlreadyDone),
        }
    }

    /// How it stands with all the notes of a clip together: done when each of them is.
    #[must_use]
    pub fn of_all(notes: &[Note]) -> Option<Self> {
        let has = |state| notes.iter().any(|note| note.state == state);
        [Self::Taken, Self::Sent, Self::Done].into_iter().find(|state| has(*state))
    }
}

/// So many letters has a note at the most.
const MOST: usize = 5000;

/// Why a note cannot be sent as it is, for the person at the page.
#[must_use]
pub fn note_problem(text: &str) -> Option<String> {
    let is = text.chars().count();
    if text.trim().is_empty() {
        Some("Napíšte, čo treba zmeniť.".into())
    } else if is > MOST {
        Some(Problem::Over(Count { what: "Znaky", is, most: MOST }).words())
    } else {
        None
    }
}

/// Why the server does not take what a page has sent. Our own page sends nothing of the kind, except
/// a text that [`note_problem`] names.
#[must_use]
pub fn sent_problem(note: &SendNote) -> Option<String> {
    let is_key = (8..=64).contains(&note.key.chars().count());
    let is_fingerprint =
        |print: &String| print.len() == 64 && print.bytes().all(|byte| byte.is_ascii_hexdigit());
    let is_moment = note.seconds.is_none_or(|seconds| seconds <= 24 * 60 * 60);
    if !is_key || !is_moment || !note.fingerprint.as_ref().is_none_or(is_fingerprint) {
        return Some("Pripomienka prišla poškodená. Načítajte stránku znova.".into());
    }
    note_problem(&note.text)
}

/// Why this is no answer to a note.
#[must_use]
pub fn answer_problem(text: &str) -> Option<String> {
    let is = text.chars().count();
    if text.trim().is_empty() {
        Some("Odpoveď je prázdna.".into())
    } else if is > MOST {
        Some(Problem::Over(Count { what: "Znaky", is, most: MOST }).words())
    } else {
        None
    }
}

/// A moment of a video: 83 is "1:23".
#[must_use]
pub fn moment(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(state: NoteState) -> Note {
        Note {
            id: 1,
            clip: "klip".into(),
            state,
            seconds: None,
            text: "a".into(),
            who: "b".into(),
            when: String::new(),
            fingerprint: None,
            answer: None,
            key: String::new(),
            plan: None,
        }
    }

    #[test]
    fn one_takes_it_and_an_answer_ends_it() {
        use NoteState::{Done, Sent, Taken};
        assert_eq!(Sent.take(), Ok(Taken));
        assert_eq!(Taken.take(), Err(NoteRefusal::AlreadyTaken));
        assert_eq!(Done.take(), Err(NoteRefusal::AlreadyDone));
        assert_eq!((Sent.answer(), Taken.answer()), (Ok(Done), Ok(Done)));
        assert_eq!(Done.answer(), Err(NoteRefusal::AlreadyDone));
        assert_eq!(NoteState::ALL.map(NoteState::is_open), [true, true, false]);
    }

    #[test]
    fn a_clip_is_done_when_all_of_its_notes_are() {
        use NoteState::{Done, Sent, Taken};
        for (all, told) in [
            (&[][..], None),
            (&[Done, Done], Some(Done)),
            (&[Done, Sent], Some(Sent)),
            (&[Sent, Taken, Done], Some(Taken)),
        ] {
            let notes: Vec<_> = all.iter().copied().map(note).collect();
            assert_eq!(NoteState::of_all(&notes), told, "{all:?}");
        }
    }

    #[test]
    fn keys_go_there_and_back() {
        for state in NoteState::ALL {
            assert_eq!(NoteState::from_key(state.key()), Some(state));
            assert_eq!(serde_json::to_value(state).unwrap(), state.key());
        }
    }

    #[test]
    fn a_note_says_something_and_has_an_end() {
        assert_eq!(note_problem("Menšie titulky"), None);
        assert_eq!(note_problem(&"č".repeat(5000)), None);
        assert!(note_problem(" \n").unwrap().contains("Napíšte"));
        assert!(note_problem(&"č".repeat(5001)).unwrap().contains("5001"));
    }

    #[test]
    fn a_moment_is_written_as_on_a_player() {
        assert_eq!([0, 23, 83, 600].map(moment), ["0:00", "0:23", "1:23", "10:00"]);
    }
}
