//! The numbers and the comments of a video that is out: what the server and the page say to each
//! other about them, and how a time is counted. A number that the service has not given is missing,
//! never 0.

use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::api::Visibility;

/// What is counted. Nothing where the service has not given the number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Numbers {
    pub views: Option<i64>,
    pub likes: Option<i64>,
    pub comments: Option<i64>,
    pub shares: Option<i64>,
    /// How long people have watched, in minutes.
    pub minutes: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    Views,
    Likes,
    Comments,
    Shares,
    Minutes,
}

impl Measure {
    /// In the order of the page.
    pub const ALL: [Self; 5] =
        [Self::Views, Self::Likes, Self::Comments, Self::Shares, Self::Minutes];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Views => "views",
            Self::Likes => "likes",
            Self::Comments => "comments",
            Self::Shares => "shares",
            Self::Minutes => "minutes",
        }
    }

    /// For the person at the page.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Views => "Zobrazenia",
            Self::Likes => "Páči sa mi",
            Self::Comments => "Komentáre",
            Self::Shares => "Zdieľania",
            Self::Minutes => "Čas pozerania",
        }
    }
}

impl Numbers {
    #[must_use]
    pub const fn get(&self, measure: Measure) -> Option<i64> {
        match measure {
            Measure::Views => self.views,
            Measure::Likes => self.likes,
            Measure::Comments => self.comments,
            Measure::Shares => self.shares,
            Measure::Minutes => self.minutes,
        }
    }

    pub const fn get_mut(&mut self, measure: Measure) -> &mut Option<i64> {
        match measure {
            Measure::Views => &mut self.views,
            Measure::Likes => &mut self.likes,
            Measure::Comments => &mut self.comments,
            Measure::Shares => &mut self.shares,
            Measure::Minutes => &mut self.minutes,
        }
    }

    /// What was given is added up; what nobody has given stays missing.
    #[must_use]
    pub fn sum<'a>(all: impl IntoIterator<Item = &'a Self>) -> Self {
        let mut sum = Self::default();
        for one in all {
            for measure in Measure::ALL {
                if let Some(more) = one.get(measure) {
                    let sum = sum.get_mut(measure);
                    *sum = Some(sum.unwrap_or(0) + more);
                }
            }
        }
        sum
    }
}

/// A day of the service: on YouTube it begins at midnight in California.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Day {
    pub date: Date,
    pub numbers: Numbers,
}

/// The numbers of one video.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counted {
    /// Of the whole time, as they were at the moment of the reading. The service does not tell the
    /// shares and the time of watching this way.
    pub now: Numbers,
    /// The oldest first. A day that the service has left out is not here.
    pub days: Vec<Day>,
    pub visibility: Visibility,
}

/// The time that a person has chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Span {
    Week,
    #[default]
    Month,
    All,
}

impl Span {
    pub const ALL: [Self; 3] = [Self::Week, Self::Month, Self::All];

    /// For the person at the page.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Week => "7 dní",
            Self::Month => "28 dní",
            Self::All => "Celý čas",
        }
    }

    /// The first day of a time that ends with `last`. The whole time has none.
    #[must_use]
    pub fn first(self, last: Date) -> Option<Date> {
        let back = match self {
            Self::Week => 6,
            Self::Month => 27,
            Self::All => return None,
        };
        Some(last.saturating_sub(jiff::Span::new().days(back)))
    }

    /// Every day of this time. One that the service has not given has no numbers. `last` is the last
    /// day that it has given of any video, so that every clip is counted for the same days.
    #[must_use]
    pub fn days(self, counted: &Counted, last: Option<Date>) -> Vec<(Date, Option<Numbers>)> {
        let (Some(last), Some(oldest)) = (last, counted.days.first()) else { return Vec::new() };
        let first = self.first(last).unwrap_or(oldest.date);
        let all = first.series(jiff::Span::new().days(1)).take_while(|date| *date <= last);
        all.map(|date| {
            let given = counted.days.iter().find(|day| day.date == date);
            (date, given.map(|day| day.numbers))
        })
        .collect()
    }

    /// What was counted in this time. Of the whole time the present numbers are the newest; the rest
    /// is there only by day.
    #[must_use]
    pub fn numbers(self, counted: &Counted, last: Option<Date>) -> Numbers {
        let days = self.days(counted, last);
        let sum = Numbers::sum(days.iter().filter_map(|(_, numbers)| numbers.as_ref()));
        if self != Self::All {
            return sum;
        }
        let mut all = counted.now;
        for measure in Measure::ALL {
            let all = all.get_mut(measure);
            // Never the sum of the days for a number that is hidden now: it would be of another time.
            if all.is_none() && matches!(measure, Measure::Shares | Measure::Minutes) {
                *all = sum.get(measure);
            }
        }
        all
    }
}

/// How it stands with the login that only reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", content = "why", rename_all = "lowercase")]
pub enum Login {
    None,
    Ready,
    /// It is there and is not used, with the reason for the person.
    Refused(String),
}

/// Who reads the numbers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reader {
    pub login: Login,
    /// It can be connected on the page, also anew.
    pub can_connect: bool,
    /// The name of its channel, once it was read.
    pub channel: Option<String>,
}

/// What the last reading has found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", content = "what", rename_all = "lowercase")]
pub enum Seen {
    /// Nobody knows which video it is: a person said that it is published.
    NoLink,
    /// It was not read yet.
    NotRead,
    Counted(Counted),
    /// The video is on this channel, and not on the one of the login.
    OtherChannel(String),
    /// The service does not show it to this login.
    Missing,
}

/// A clip that is out, with its numbers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipNumbers {
    pub slug: String,
    pub title: String,
    pub link: Option<String>,
    /// The folder of the clip is still there, so it has a page.
    pub is_there: bool,
    /// When it was read, in UTC.
    pub read: Option<String>,
    pub seen: Seen,
    /// Why there is nothing newer, or no days, for the person.
    pub trouble: Option<String>,
}

/// `GET /api/statistics`, all clips that are out, and `GET /api/clips/{slug}/statistics`, only this
/// one, or none when it is not out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Statistics {
    pub reader: Reader,
    /// A reading goes on, and there will be more soon.
    pub is_reading: bool,
    /// The last day that the service has given of any video.
    pub last: Option<Date>,
    pub clips: Vec<ClipNumbers>,
}

/// `GET /api/clips/{slug}/comments`. They are read when somebody asks and are kept nowhere.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", content = "what", rename_all = "lowercase")]
pub enum Comments {
    Given(Given),
    /// The key is not there yet.
    NoKey,
    /// Nobody can write one at this video.
    Off,
    Private,
    /// The service does not show them to everybody.
    Hidden,
    /// The questions of this day are used up.
    Quota,
    BadKey,
    NotEnabled,
    Silent,
    /// Nobody knows which video it is.
    NoLink,
    OtherChannel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Given {
    /// The newest first.
    pub list: Vec<Comment>,
    /// There are older ones, which are not here.
    pub is_more: bool,
}

/// The words of a stranger: they are shown as text and never as anything else.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    /// Opens this very comment at the service, to answer it there.
    pub link: String,
    pub who: String,
    pub text: String,
    /// In UTC.
    pub when: String,
    pub likes: Option<i64>,
    pub replies: Vec<Self>,
    /// There are more of them than these.
    pub has_more_replies: bool,
}

impl Comments {
    /// For the person at the page, when there are none to show.
    #[must_use]
    pub const fn words(&self) -> Option<&'static str> {
        Some(match self {
            Self::Given(Given { list, .. }) if list.is_empty() => {
                "Zatiaľ tu nie je žiadny komentár."
            }
            Self::Given(_) => return None,
            Self::NoKey => "Komentáre ešte nie sú nastavené. Štatistiky fungujú aj bez nich.",
            Self::Off => "Komentáre sú pri tomto videu na YouTube vypnuté.",
            Self::Private => {
                "Video je na YouTube súkromné, preto sa jeho komentáre nedajú načítať. Zobrazia sa, keď bude verejné."
            }
            Self::Hidden => {
                "YouTube komentáre k tomuto videu neukázal. Video je asi súkromné alebo zmazané."
            }
            Self::Quota => {
                "YouTube dovolí za deň iba určitý počet otázok a ten sa už minul. Komentáre znova ukáže po 9. hodine ráno."
            }
            Self::BadKey => {
                "YouTube neprijal kľúč, ktorým sa komentáre čítajú. Musí sa na to pozrieť technik."
            }
            Self::NotEnabled => {
                "Čítanie komentárov ešte nie je v Google zapnuté. Musí sa na to pozrieť technik."
            }
            Self::Silent => "YouTube komentáre teraz neposlal. Skúste to o chvíľu znova.",
            Self::NoLink => {
                "Nevieme, ktoré video na YouTube to je, preto sa jeho komentáre nedajú načítať."
            }
            Self::OtherChannel => {
                "Video nie je na pripojenom kanáli, preto jeho komentáre neukazujeme."
            }
        })
    }
}

/// The id of a YouTube video, from the link that was kept when it went out.
#[must_use]
pub fn video_id(link: &str) -> Option<&str> {
    let id = link.strip_prefix("https://www.youtube.com/shorts/")?;
    let is_right = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    (!id.is_empty() && id.len() <= 64 && id.bytes().all(is_right)).then_some(id)
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    fn day(on: i8, views: Option<i64>, shares: Option<i64>) -> Day {
        let numbers = Numbers { views, shares, ..Numbers::default() };
        Day { date: date(2026, 12, on), numbers }
    }

    fn counted(days: Vec<Day>) -> Counted {
        let now =
            Numbers { views: Some(100), likes: None, comments: Some(0), ..Numbers::default() };
        Counted { now, days, visibility: Visibility::Public }
    }

    #[test]
    fn what_was_not_given_is_missing_and_not_zero() {
        let one = counted(vec![day(1, Some(3), None), day(3, Some(4), None)]);
        let week = Span::Week.numbers(&one, Some(date(2026, 12, 3)));
        assert_eq!((week.views, week.shares, week.likes), (Some(7), None, None));
        // Nothing at all of these seven days.
        assert_eq!(Span::Week.numbers(&one, Some(date(2026, 12, 20))), Numbers::default());
        assert_eq!(Span::Week.numbers(&one, None), Numbers::default());
        // A zero that was given is one.
        let one = counted(vec![day(3, Some(0), Some(0))]);
        assert_eq!(Span::Week.numbers(&one, Some(date(2026, 12, 3))).views, Some(0));
    }

    #[test]
    fn a_time_has_as_many_days_as_it_says() {
        let one = counted((1..=28).map(|on| day(on, Some(1), Some(2))).collect());
        let last = Some(date(2026, 12, 28));
        for (span, days) in [(Span::Week, 7), (Span::Month, 28), (Span::All, 28)] {
            assert_eq!(span.days(&one, last).len(), days, "{span:?}");
        }
        assert_eq!(Span::Week.numbers(&one, last).shares, Some(14));
        assert_eq!(Span::Week.days(&one, last)[0].0, date(2026, 12, 22));
        // Over the end of a month.
        assert_eq!(Span::Week.first(date(2027, 1, 2)), Some(date(2026, 12, 27)));
    }

    #[test]
    fn a_day_that_was_left_out_is_seen() {
        let one = counted(vec![day(1, Some(3), None), day(3, Some(4), None)]);
        let days = Span::All.days(&one, Some(date(2026, 12, 4)));
        let views: Vec<_> = days.iter().map(|(_, n)| n.and_then(|n| n.views)).collect();
        assert_eq!(views, [Some(3), None, Some(4), None]);
    }

    #[test]
    fn the_whole_time_is_what_the_service_says_now() {
        let one = counted(vec![day(1, Some(3), Some(5)), day(2, Some(4), Some(6))]);
        let all = Span::All.numbers(&one, Some(date(2026, 12, 2)));
        assert_eq!((all.views, all.comments, all.shares), (Some(100), Some(0), Some(11)));
        // Hidden likes stay hidden.
        assert_eq!(all.likes, None);
        assert_eq!(Span::All.numbers(&counted(Vec::new()), None).views, Some(100));
    }

    #[test]
    fn a_video_is_known_by_its_link() {
        assert_eq!(video_id("https://www.youtube.com/shorts/a-B_9"), Some("a-B_9"));
        for bad in [
            "https://www.youtube.com/shorts/",
            "https://www.youtube.com/shorts/a,b",
            "https://www.youtube.com/shorts/a?b=c",
            "https://www.instagram.com/reel/abc/",
        ] {
            assert_eq!(video_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn each_reason_for_no_comments_has_its_own_words() {
        let none = Given { list: Vec::new(), is_more: false };
        let all = [
            Comments::Given(none),
            Comments::NoKey,
            Comments::Off,
            Comments::Private,
            Comments::Hidden,
            Comments::Quota,
            Comments::BadKey,
            Comments::NotEnabled,
            Comments::Silent,
            Comments::NoLink,
            Comments::OtherChannel,
        ];
        let words: std::collections::BTreeSet<_> = all.iter().map(Comments::words).collect();
        assert_eq!(words.len(), all.len());
        assert!(!words.contains(&None));
    }
}
