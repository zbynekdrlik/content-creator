//! The numbers of our videos on YouTube. This part only reads: apart from Google's address for logins
//! every call is a GET, and a test holds the list of them. Its login may do nothing but read.
//!
//! Read on 29.12.2026:
//! - <https://developers.google.com/youtube/v3/docs/videos/list>, 50 videos at once; one that the
//!   login must not see is left out of the answer;
//! - <https://developers.google.com/youtube/analytics/channel_reports#video-reports>: "User activity
//!   by country for specific time periods" has the dimension `day`, the filter `video` and all the
//!   metrics that are asked for here;
//! - <https://developers.google.com/youtube/analytics/dimensions>: a day begins at midnight in
//!   California, and the last days are missing from the answer.

use std::collections::BTreeMap;
use std::time::SystemTime;

use cc_core::api::Visibility;
use cc_core::stats::{Counted, Day, Login, Measure, Numbers};
use futures_util::{StreamExt as _, stream};
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde_json::Value;

use crate::secrets::Secrets;
use crate::session::{Channel, Grant, NoAnswer, OwnLogin, Session, number};

/// So many videos fit in one question.
const AT_ONCE: usize = 50;
/// So many questions about the days run at the same time.
const SIDE_BY_SIDE: usize = 4;
/// The column of a report for each number.
const COLUMNS: [(Measure, &str); 5] = [
    (Measure::Views, "views"),
    (Measure::Likes, "likes"),
    (Measure::Comments, "comments"),
    (Measure::Shares, "shares"),
    (Measure::Minutes, "estimatedMinutesWatched"),
];

/// What one reading has found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    /// The name of the channel of the login.
    pub channel: String,
    /// One that YouTube does not show to this login is not here.
    pub videos: BTreeMap<String, ReadVideo>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadVideo {
    /// The days are empty when they could not be read, and then there is the reason.
    Ours(Counted, Option<NoAnswer>),
    /// It is on the channel of this name.
    OtherChannel(String),
}

impl Session<'_> {
    /// The present numbers of at most [`AT_ONCE`] videos, and since when each is out.
    async fn now(&self, channel: &Channel, ids: &[String]) -> Result<Vec<Now>, NoAnswer> {
        let at = format!("{}/youtube/v3/videos", self.tools.settings.youtube_data);
        let ids = ids.join(",");
        let told = self.get(at, &[("part", "snippet,statistics,status"), ("id", &ids)]).await;
        let told = told.map_err(|(why, _)| why)?;
        // Without the list nobody knows whether a video is missing.
        let all = told["items"].as_array().ok_or(NoAnswer::Silent)?;
        Ok(all.iter().filter_map(|video| now(channel, video)).collect())
    }

    async fn days(&self, id: &str, from: Date, to: Date) -> Result<Vec<Day>, NoAnswer> {
        let at = format!("{}/v2/reports", self.tools.settings.youtube_analytics);
        let metrics = COLUMNS.map(|(_, name)| name).join(",");
        let query = [
            ("ids", "channel==MINE"),
            ("startDate", &from.to_string()),
            ("endDate", &to.to_string()),
            ("dimensions", "day"),
            ("metrics", &metrics),
            ("filters", &format!("video=={id}")),
            ("sort", "day"),
        ];
        let told = self.get(at, &query).await.map_err(|(why, _)| why)?;
        days(&told).ok_or(NoAnswer::Silent)
    }
}

struct Now {
    id: String,
    /// The first day of its report.
    from: Date,
    video: ReadVideo,
}

/// Midnight of YouTube.
fn california() -> TimeZone {
    // The table of zones is a part of this program, so this one is there.
    TimeZone::get("America/Los_Angeles").unwrap_or(TimeZone::UTC)
}

fn now(channel: &Channel, video: &Value) -> Option<Now> {
    let id = video["id"].as_str()?.to_owned();
    let (about, counts) = (&video["snippet"], &video["statistics"]);
    let begun: Timestamp = about["publishedAt"].as_str()?.parse().ok()?;
    let from = begun.to_zoned_datetime(california()).date();
    let owner = about["channelId"].as_str()?;
    if owner != channel.id {
        let name = about["channelTitle"].as_str().unwrap_or(owner).into();
        return Some(Now { id, from, video: ReadVideo::OtherChannel(name) });
    }
    let now = Numbers {
        views: number(&counts["viewCount"]),
        // Left out when the channel hides them.
        likes: number(&counts["likeCount"]),
        comments: number(&counts["commentCount"]),
        shares: None,
        minutes: None,
    };
    let visibility = match video["status"]["privacyStatus"].as_str() {
        Some("private") => Visibility::Private,
        Some("unlisted") => Visibility::Unlisted,
        _ => Visibility::Public,
    };
    let counted = Counted { now, days: Vec::new(), since: from, visibility };
    Some(Now { id, from, video: ReadVideo::Ours(counted, None) })
}

/// The rows of a report. Without any data there are none; what is no report at all gives nothing.
fn days(told: &Value) -> Option<Vec<Day>> {
    let heads = told["columnHeaders"].as_array()?;
    let place = |name: &str| heads.iter().position(|head| head["name"] == name);
    let date = place("day")?;
    let columns = COLUMNS.map(|(measure, name)| (measure, place(name)));
    let Some(rows) = told["rows"].as_array() else { return Some(Vec::new()) };
    let mut days = Vec::new();
    for row in rows {
        let mut numbers = Numbers::default();
        for (measure, place) in columns {
            *numbers.get_mut(measure) = place.and_then(|place| number(row.get(place)?));
        }
        days.push(Day { date: row.get(date)?.as_str()?.parse().ok()?, numbers });
    }
    days.sort_by_key(|day| day.date);
    Some(days)
}

/// Reads the numbers. Nothing here can publish, answer, change or delete.
pub struct Reading(pub(crate) OwnLogin);

impl Reading {
    /// How it stands with the login.
    #[must_use]
    pub fn login(&self) -> Login {
        self.0.login()
    }

    /// When the login was written; another one has another time.
    #[must_use]
    pub fn written(&self) -> Option<SystemTime> {
        self.0.written()
    }

    /// What Google has said about the login since this was asked last.
    pub fn take_grant(&self) -> Option<Grant> {
        self.0.take_grant()
    }

    /// Whether the application at Google is there.
    #[must_use]
    pub fn can_connect(&self) -> bool {
        self.0.can_connect()
    }

    /// Reads the present numbers of these videos and all their days.
    ///
    /// # Errors
    /// When there is no login, or YouTube gives no numbers at all. When only the days of a video
    /// could not be read, it is among the videos with the reason.
    pub async fn read(&self, ids: &[String]) -> Result<Read, NoAnswer> {
        let secrets = Secrets::default();
        let (session, channel) = self.0.open(&secrets).await?;
        let mut found = Vec::new();
        for some in ids.chunks(AT_ONCE) {
            found.extend(session.now(&channel, some).await?);
        }
        let today = Timestamp::now().to_zoned_datetime(california()).date();
        let session = &session;
        let videos = stream::iter(found).map(async |Now { id, from, video }| {
            let ReadVideo::Ours(counted, _) = video else { return (id, video) };
            let (days, why) = match session.days(&id, from.min(today), today).await {
                Ok(days) => (days, None),
                Err(why) => (Vec::new(), Some(why)),
            };
            (id, ReadVideo::Ours(Counted { days, ..counted }, why))
        });
        let videos = videos.buffer_unordered(SIDE_BY_SIDE).collect().await;
        Ok(Read { channel: channel.title, videos })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_report_is_read_by_the_names_of_its_columns() {
        let heads = |all: &[&str]| -> Value { all.iter().map(|n| json!({ "name": n })).collect() };
        let told = json!({ "columnHeaders": heads(&["day", "shares", "views"]),
            "rows": [["2026-12-02", 1, 20.0], ["2026-12-01", null, 0]] });
        let days = days(&told).unwrap();
        assert_eq!(days[0].date.to_string(), "2026-12-01");
        assert_eq!((days[0].numbers.views, days[0].numbers.shares), (Some(0), None));
        assert_eq!((days[1].numbers.views, days[1].numbers.shares), (Some(20), Some(1)));
        // The answer has no such column.
        assert_eq!(days[1].numbers.likes, None);
        // Without data there are no rows, and what is no report is no answer.
        assert_eq!(super::days(&json!({ "columnHeaders": heads(&["day"]) })), Some(Vec::new()));
        assert_eq!(super::days(&json!({})), None);
        let odd = json!({ "columnHeaders": heads(&["day"]), "rows": [["yesterday"]] });
        assert_eq!(super::days(&odd), None);
    }

    #[test]
    fn a_count_that_is_left_out_is_missing() {
        let channel = Channel { id: "ours".into(), title: "x".into() };
        let video = json!({ "id": "v", "snippet": { "channelId": "ours",
            "publishedAt": "2026-12-02T03:00:00Z" }, "statistics": { "viewCount": "7" } });
        let found = now(&channel, &video).unwrap();
        // In California it was still the day before.
        assert_eq!(found.from.to_string(), "2026-12-01");
        let ReadVideo::Ours(counted, None) = found.video else { panic!("not ours") };
        assert_eq!((counted.now.views, counted.now.likes), (Some(7), None));
    }
}
