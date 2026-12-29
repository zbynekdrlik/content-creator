//! A press that waits for its time. The server keeps it and publishes then.

use std::time::Duration;

use jiff::civil::DateTime;
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::{Refusal, api};

/// A plan that is late by more than this does not go out by itself.
pub const LATEST: Duration = Duration::from_hours(2);
/// Later than this is told to the person.
const ON_TIME: SignedDuration = SignedDuration::from_mins(2);
const A_YEAR: SignedDuration = SignedDuration::from_hours(366 * 24);

/// How it stands with a plan. One that was cancelled is not told.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanState {
    Waiting,
    /// The attempt has begun; what came of it is the state of the post.
    Begun,
    /// Nothing went out.
    Missed,
}

impl PlanState {
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Begun => "begun",
            Self::Missed => "missed",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        [Self::Waiting, Self::Begun, Self::Missed].into_iter().find(|state| state.key() == key)
    }
}

/// Whether a plan for `at` is too late to go out by itself.
#[must_use]
pub fn is_too_late(at: Timestamp, now: Timestamp) -> bool {
    now.duration_since(at) > SignedDuration::try_from(LATEST).unwrap_or(SignedDuration::ZERO)
}

/// Whether the person is told that it went out late.
#[must_use]
pub fn is_late(at: Timestamp, begun: Timestamp) -> bool {
    begun.duration_since(at) > ON_TIME
}

/// Why a time cannot be planned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrongTime {
    Past,
    TooFar,
    /// The clocks go forward over it.
    NotThere,
    /// The clocks go back over it.
    Twice,
}

impl WrongTime {
    /// For the person at the page.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Past => "Tento čas už prešiel. Vyberte neskorší.",
            Self::TooFar => "Naplánovať sa dá najviac na rok dopredu.",
            Self::NotThere => {
                "Tento čas v ten deň nebude: hodiny sa posúvajú dopredu. Vyberte iný."
            }
            Self::Twice => {
                "Tento čas bude v ten deň dvakrát: hodiny sa posúvajú dozadu. Vyberte iný."
            }
        }
    }
}

/// The moment of a time on the wall in `zone`.
///
/// # Errors
/// When there is no such moment, there are two, or it cannot be planned `now`.
pub fn moment_of(local: DateTime, zone: &TimeZone, now: Timestamp) -> Result<Timestamp, WrongTime> {
    let at = zone.to_ambiguous_timestamp(local);
    match at.offset() {
        AmbiguousOffset::Unambiguous { .. } => {}
        AmbiguousOffset::Gap { .. } => return Err(WrongTime::NotThere),
        AmbiguousOffset::Fold { .. } => return Err(WrongTime::Twice),
    }
    // Beyond the last year that there is.
    let at = at.unambiguous().map_err(|_| WrongTime::TooFar)?;
    if at <= now {
        Err(WrongTime::Past)
    } else if at.duration_since(now) > A_YEAR {
        Err(WrongTime::TooFar)
    } else {
        Ok(at)
    }
}

/// Why nothing goes out by a plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    TooLate,
    NoVideo,
    VideoChanged,
    NoTexts,
    TextChanged,
    NotConnected,
    /// In words: the login is refused, or the text breaks a rule.
    Told(String),
    /// The post is not one that can be pressed.
    State(Refusal),
}

impl Stop {
    /// For the person at the page.
    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::TooLate => {
                "Od naplánovaného času prešli viac ako 2 hodiny, napríklad preto, že server nebežal.".into()
            }
            Self::NoVideo => "Video na serveri nie je alebo sa nedá prečítať.".into(),
            Self::VideoChanged => "Video sa od naplánovania zmenilo.".into(),
            Self::NoTexts => "Texty ku klipu chýbajú alebo sú poškodené.".into(),
            Self::TextChanged => "Text sa od naplánovania zmenil.".into(),
            Self::NotConnected => api::Error::NotConnected.words(),
            Self::Told(words) => words.clone(),
            Self::State(refusal) => api::Error::State(*refusal).words(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rules of our zone; its table is only in the server.
    fn zone() -> TimeZone {
        TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap()
    }

    fn moment(local: &str, now: &str) -> Result<String, WrongTime> {
        let at = moment_of(local.parse().unwrap(), &zone(), now.parse().unwrap());
        at.map(|at| at.to_string())
    }

    #[test]
    fn a_time_on_the_wall_is_a_moment() {
        let now = "2026-12-29T10:00:00Z";
        assert_eq!(moment("2026-12-29T19:00", now).unwrap(), "2026-12-29T18:00:00Z");
        assert_eq!(moment("2027-07-01T19:00", now).unwrap(), "2027-07-01T17:00:00Z");
    }

    #[test]
    fn a_time_has_to_be_ahead_and_not_further_than_a_year() {
        let now = "2026-12-29T10:00:00Z";
        for past in ["2026-12-29T11:00", "2026-12-28T19:00", "0001-01-01T00:00"] {
            assert_eq!(moment(past, now), Err(WrongTime::Past), "{past}");
        }
        assert!(moment("2026-12-29T11:01", now).is_ok());
        assert!(moment("2027-12-29T19:00", now).is_ok());
        for far in ["2027-12-31T19:00", "9999-12-31T23:59"] {
            assert_eq!(moment(far, now), Err(WrongTime::TooFar), "{far}");
        }
    }

    #[test]
    fn on_the_day_of_a_clock_change_an_unclear_time_is_refused() {
        let now = "2026-12-29T10:00:00Z";
        assert_eq!(moment("2027-03-28T02:30", now), Err(WrongTime::NotThere));
        assert_eq!(moment("2027-10-31T02:30", now), Err(WrongTime::Twice));
        assert_eq!(moment("2027-03-28T03:00", now).unwrap(), "2027-03-28T01:00:00Z");
        assert_eq!(moment("2027-10-31T03:00", now).unwrap(), "2027-10-31T02:00:00Z");
    }

    #[test]
    fn two_hours_late_is_the_last_moment() {
        let at: Timestamp = "2026-12-29T18:00:00Z".parse().unwrap();
        let after = |seconds| at + SignedDuration::from_secs(seconds);
        assert!(!is_too_late(at, after(-60)) && !is_too_late(at, after(2 * 60 * 60)));
        assert!(is_too_late(at, after(2 * 60 * 60 + 1)));
        assert!(!is_late(at, after(30)) && is_late(at, after(60 * 60)));
    }

    #[test]
    fn keys_go_there_and_back() {
        for state in [PlanState::Waiting, PlanState::Begun, PlanState::Missed] {
            assert_eq!(PlanState::from_key(state.key()), Some(state));
        }
        assert_eq!(PlanState::from_key("cancelled"), None);
    }
}
