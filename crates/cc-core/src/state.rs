use serde::{Deserialize, Serialize};

/// How far one clip is on one service.
///
/// ```text
/// Draft ──press──> Publishing ──> Published
///   ^                  ├────────> Failed ──press──> Publishing
///   └──"not there"── Unknown <──"it is there", and back──> Published
/// ```
///
/// Draft and Failed also become Published when a person says that it is out by another way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Draft,
    Publishing,
    /// Out.
    Published,
    /// Surely not out, so it may be tried again.
    Failed,
    /// It may be out. Somebody has to look at the account before it goes on.
    Unknown,
}

/// Why something is not done with a post in this state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Refusal {
    AlreadyPublishing,
    AlreadyPublished,
    LookFirst,
    /// The service may still be working on it.
    TooEarly,
    NothingToConfirm,
    /// This is about an older press than the last one.
    OldAttempt,
    /// It waits for its time; the plan has to be cancelled first.
    Planned,
    /// A note is newer than the plan and not answered yet.
    OpenNote,
    /// There is an open note that the page has not shown to the person.
    UnseenNote,
    /// So many went to this service today that something may be wrong.
    TooMany,
    /// Something of it is out or may be, or a plan waits, so it cannot be thrown away.
    InUse,
    /// This is about a plan that does not wait any more, or was moved.
    OldPlan,
}

impl State {
    pub const ALL: [Self; 5] =
        [Self::Draft, Self::Publishing, Self::Published, Self::Failed, Self::Unknown];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Publishing => "publishing",
            Self::Published => "published",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.key() == key)
    }

    /// The press of "Zverejniť".
    ///
    /// # Errors
    /// When the clip is out, may be out, or is on its way.
    pub const fn press(self) -> Result<Self, Refusal> {
        match self {
            Self::Draft | Self::Failed => Ok(Self::Publishing),
            Self::Publishing => Err(Refusal::AlreadyPublishing),
            Self::Published => Err(Refusal::AlreadyPublished),
            Self::Unknown => Err(Refusal::LookFirst),
        }
    }

    /// Whether the text can still be changed.
    ///
    /// # Errors
    /// When the text has gone out or is on its way.
    pub const fn edit(self) -> Result<(), Refusal> {
        match self {
            Self::Draft | Self::Failed => Ok(()),
            Self::Publishing => Err(Refusal::AlreadyPublishing),
            Self::Published => Err(Refusal::AlreadyPublished),
            Self::Unknown => Err(Refusal::LookFirst),
        }
    }

    /// Somebody looked at the account and says whether the clip is there.
    ///
    /// # Errors
    /// When the result is not unknown.
    pub const fn looked(self, is_there: bool) -> Result<Self, Refusal> {
        match self {
            Self::Unknown if is_there => Ok(Self::Published),
            Self::Unknown => Ok(Self::Draft),
            _ => Err(Refusal::NothingToConfirm),
        }
    }

    /// A person says that the clip is out by another way, as by hand in the app of the service.
    ///
    /// # Errors
    /// When it went out from here, or may have.
    pub const fn already_out(self) -> Result<Self, Refusal> {
        match self.edit() {
            Ok(()) => Ok(Self::Published),
            Err(refusal) => Err(refusal),
        }
    }

    /// A person takes back "it is there". What the service itself said stays.
    ///
    /// # Errors
    /// When it was not a person who said so.
    pub const fn take_back(self, by_hand: bool) -> Result<Self, Refusal> {
        match self {
            Self::Published if by_hand => Ok(Self::Unknown),
            _ => Err(Refusal::NothingToConfirm),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_surely_not_out_can_be_pressed() {
        assert_eq!(State::Draft.press(), Ok(State::Publishing));
        assert_eq!(State::Failed.press(), Ok(State::Publishing));
        assert_eq!(State::Publishing.press(), Err(Refusal::AlreadyPublishing));
        assert_eq!(State::Published.press(), Err(Refusal::AlreadyPublished));
        assert_eq!(State::Unknown.press(), Err(Refusal::LookFirst));
    }

    #[test]
    fn what_can_be_pressed_can_be_edited() {
        for state in State::ALL {
            assert_eq!(state.press().err(), state.edit().err());
            assert_eq!(state.press().err(), state.already_out().err());
        }
    }

    #[test]
    fn a_person_decides_only_what_is_unknown() {
        assert_eq!(State::Unknown.looked(true), Ok(State::Published));
        assert_eq!(State::Unknown.looked(false), Ok(State::Draft));
        for state in [State::Draft, State::Publishing, State::Published, State::Failed] {
            assert_eq!(state.looked(false), Err(Refusal::NothingToConfirm));
        }
    }

    #[test]
    fn only_a_person_is_taken_back() {
        assert_eq!(State::Published.take_back(true), Ok(State::Unknown));
        assert_eq!(State::Published.take_back(false), Err(Refusal::NothingToConfirm));
        assert_eq!(State::Draft.take_back(true), Err(Refusal::NothingToConfirm));
    }

    #[test]
    fn keys_go_there_and_back() {
        for state in State::ALL {
            assert_eq!(State::from_key(state.key()), Some(state));
            assert_eq!(serde_json::to_value(state).unwrap(), state.key());
        }
    }
}
