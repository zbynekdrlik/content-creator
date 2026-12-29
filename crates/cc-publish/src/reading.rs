//! The numbers and comments of our videos on YouTube. This part only reads: apart from Google's
//! address for logins every call is a GET, and a test holds the list of them. Its login is another
//! one than the login that publishes, and it may do nothing but read.
//!
//! Read on 29.12.2026:
//! - <https://developers.google.com/youtube/v3/docs/videos/list>, 50 videos at once; one that the
//!   login must not see is left out of the answer;
//! - <https://developers.google.com/youtube/analytics/channel_reports#video-reports>: "User activity
//!   by country for specific time periods" has the dimension `day`, the filter `video` and all the
//!   metrics that are asked for here;
//! - <https://developers.google.com/youtube/analytics/dimensions>: a day begins at midnight in
//!   California, and the last days are missing from the answer;
//! - <https://developers.google.com/youtube/v3/docs/commentThreads/list>: public comments need a
//!   key and no login; the only permission that it names could also write and delete;
//! - <https://docs.cloud.google.com/docs/authentication/api-keys-use>: the key in a header, so it is
//!   in no address.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use cc_core::api::{Purpose, Visibility};
use cc_core::stats::{Comment, Comments, Counted, Day, Given, Login, Measure, Numbers};
use futures_util::{StreamExt as _, stream};
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use reqwest::header::HeaderValue;
use serde_json::Value;

use crate::accounts::{Accounts, Google, Key};
use crate::http::{Answer, SHORT, ask, send};
use crate::permissions::{self, listed};
use crate::proof::{Trouble, Why};
use crate::secrets::Secrets;
use crate::youtube::OVER;
use crate::{GoogleLogin, NotConnected, Settings, Tools, google_login};

/// The login that only reads.
pub const LOGIN: &str = "youtube-read.json";
/// `{"key": "…"}` of the application at Google.
const KEY: &str = "youtube-key.json";

/// So many videos fit in one question.
const AT_ONCE: usize = 50;
/// So many questions about the days run at the same time.
const SIDE_BY_SIDE: usize = 4;
/// The most comments that one answer can have.
const COMMENTS: usize = 100;

/// The column of a report for each number.
const COLUMNS: [(Measure, &str); 5] = [
    (Measure::Views, "views"),
    (Measure::Likes, "likes"),
    (Measure::Comments, "comments"),
    (Measure::Shares, "shares"),
    (Measure::Minutes, "estimatedMinutesWatched"),
];

/// Why there are no numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoNumbers {
    /// The login does not count any more.
    Over,
    TooMuch,
    TooLittle,
    NoChannel,
    /// The questions of this day are used up.
    Quota,
    /// The application at Google may not ask this service.
    NotEnabled,
    /// No answer, or one that makes no sense.
    Silent,
}

impl NoNumbers {
    /// For the person at the page.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Over => {
                "Prihlásenie na čítanie štatistík vypršalo alebo ho niekto zrušil. Pripojte ho znova."
            }
            Self::TooMuch => {
                "Prihlásenie na štatistiky smie viac než len čítať, preto sa nepoužije. Pripojte ho znova."
            }
            Self::TooLittle => {
                "Prihláseniu na štatistiky chýba niektoré z povolení. Pripojte ho znova a na stránke Google zaškrtnite obe."
            }
            Self::NoChannel => {
                "Pripojený účet Google nemá na YouTube kanál. Pripojte ten, ktorý kanál má."
            }
            Self::Quota => {
                "YouTube dovolí za deň iba určitý počet otázok a ten sa už minul. Štatistiky znova ukáže po 9. hodine ráno."
            }
            Self::NotEnabled => {
                "Čítanie štatistík ešte nie je v Google zapnuté. Musí sa na to pozrieť technik."
            }
            Self::Silent => "YouTube štatistiky teraz neposlal. Skúsime to znova.",
        }
    }

    /// Nothing but another login helps.
    const fn is_about_login(self) -> bool {
        matches!(self, Self::Over | Self::TooMuch | Self::TooLittle | Self::NoChannel)
    }
}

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
    Ours(Counted, Option<NoNumbers>),
    /// It is on the channel of this name.
    OtherChannel(String),
}

struct Channel {
    id: String,
    title: String,
}

/// The words with which Google says what is wrong. Some come in `errors`, some in `details`:
/// <https://developers.google.com/youtube/v3/docs/errors>.
fn reasons(answer: &Answer) -> Vec<String> {
    let told = answer.json();
    let error = &told["error"];
    let lists = ["errors", "details"].into_iter().filter_map(|name| error[name].as_array());
    let named = lists.flatten().map(|one| &one["reason"]).chain([&error["status"]]);
    named.filter_map(Value::as_str).map(Into::into).collect()
}

impl From<&Answer> for NoNumbers {
    fn from(answer: &Answer) -> Self {
        let reasons = reasons(answer);
        let has = |all: &[&str]| reasons.iter().any(|one| all.contains(&one.as_str()));
        if has(&["quotaExceeded", "dailyLimitExceeded"]) {
            Self::Quota
        } else if has(&["accessNotConfigured", "SERVICE_DISABLED"]) {
            Self::NotEnabled
        } else if has(&["youtubeSignupRequired"]) {
            Self::NoChannel
        } else {
            Self::Silent
        }
    }
}

/// Why there are no comments, from the answer of YouTube.
fn no_comments(answer: &Answer) -> Comments {
    let reasons = reasons(answer);
    let has = |all: &[&str]| reasons.iter().any(|one| all.contains(&one.as_str()));
    // A fault of the key comes first: it may be told as "forbidden" too.
    if reasons.iter().any(|one| one.starts_with("API_KEY_") || one.starts_with("key")) {
        return Comments::BadKey;
    }
    match NoNumbers::from(answer) {
        NoNumbers::Quota => Comments::Quota,
        NoNumbers::NotEnabled => Comments::NotEnabled,
        _ if has(&["commentsDisabled"]) => Comments::Off,
        _ if has(&["videoNotFound", "forbidden"]) => Comments::Hidden,
        _ => Comments::Silent,
    }
}

/// What the token may do; see `youtube::check`, which asks the same about the other login.
pub async fn check(tools: Tools<'_>, token: &str) -> Result<(), Trouble> {
    let at = format!("{}/tokeninfo", tools.settings.google_login);
    let answer = ask(tools.http.post(at).form(&[("access_token", token)])).await?;
    let told = answer.json();
    permissions::YOUTUBE_READ.check(&listed(told["scope"].as_str().unwrap_or_default()))
}

/// The login while it reads.
struct Session<'a> {
    tools: Tools<'a>,
    token: String,
}

impl Session<'_> {
    /// A question that changes nothing. What went wrong is written to the log without any secret.
    async fn get(&self, at: String, query: &[(&str, &str)]) -> Result<Value, NoNumbers> {
        let request = self.tools.http.get(at).query(query).bearer_auth(&self.token);
        match send(request, SHORT).await {
            Ok(answer) if answer.is_good() => Ok(answer.json()),
            Ok(answer) => {
                self.log(&answer.told());
                Err(NoNumbers::from(&answer))
            }
            Err(trouble) => {
                self.log(&trouble.answer);
                Err(NoNumbers::Silent)
            }
        }
    }

    fn log(&self, told: &str) {
        let told = self.tools.secrets.clean(told);
        tracing::warn!(told, "YouTube has not given its numbers");
    }

    async fn channel(&self) -> Result<Channel, NoNumbers> {
        let at = format!("{}/youtube/v3/channels", self.tools.settings.youtube_data);
        let told = self.get(at, &[("part", "snippet"), ("mine", "true")]).await?;
        let Some(channel) = told["items"].as_array().and_then(|all| all.first()) else {
            // An answer of its own kind without a channel says that there is none.
            let is_whole = told["kind"] == "youtube#channelListResponse";
            return Err(if is_whole { NoNumbers::NoChannel } else { NoNumbers::Silent });
        };
        let text = |value: &Value| value.as_str().map(ToOwned::to_owned);
        let (id, title) = (text(&channel["id"]), text(&channel["snippet"]["title"]));
        let id = id.ok_or(NoNumbers::Silent)?;
        Ok(Channel { title: title.unwrap_or_else(|| id.clone()), id })
    }

    /// The present numbers of at most [`AT_ONCE`] videos, and since when each is out.
    async fn now(&self, channel: &Channel, ids: &[String]) -> Result<Vec<Now>, NoNumbers> {
        let at = format!("{}/youtube/v3/videos", self.tools.settings.youtube_data);
        let ids = ids.join(",");
        let told = self.get(at, &[("part", "snippet,statistics,status"), ("id", &ids)]).await?;
        // Without the list nobody knows whether a video is missing.
        let all = told["items"].as_array().ok_or(NoNumbers::Silent)?;
        Ok(all.iter().filter_map(|video| now(channel, video)).collect())
    }

    async fn days(&self, id: &str, from: Date, to: Date) -> Result<Vec<Day>, NoNumbers> {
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
        let told = self.get(at, &query).await?;
        days(&told).ok_or(NoNumbers::Silent)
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

/// A number, which the Data API writes as a text.
fn number(value: &Value) -> Option<i64> {
    // A report may write a whole number as 12.0.
    #[allow(clippy::cast_possible_truncation)]
    let rounded = || value.as_f64().map(|number| number.round() as i64);
    value.as_str().map_or_else(|| value.as_i64().or_else(rounded), |text| text.parse().ok())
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
    let counted = Counted { now, days: Vec::new(), visibility };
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

fn comment(video: &str, told: &Value, replies: Vec<Comment>, all: i64) -> Option<Comment> {
    let (id, about) = (told["id"].as_str()?, &told["snippet"]);
    let text = |name: &str| about[name].as_str().unwrap_or_default().to_owned();
    let query = [("v", video), ("lc", id)];
    let link = reqwest::Url::parse_with_params("https://www.youtube.com/watch", query).ok()?;
    let has_more_replies = i64::try_from(replies.len()).is_ok_and(|given| given < all);
    Some(Comment {
        link: link.into(),
        who: text("authorDisplayName"),
        text: text("textDisplay"),
        when: text("publishedAt"),
        likes: number(&about["likeCount"]),
        replies,
        has_more_replies,
    })
}

fn comments(video: &str, told: &Value) -> Option<Given> {
    let thread = |thread: &Value| {
        let replies = thread["replies"]["comments"].as_array().into_iter().flatten();
        let mut replies: Vec<Comment> =
            replies.filter_map(|reply| comment(video, reply, Vec::new(), 0)).collect();
        // All of these times are written the same way.
        replies.sort_by(|a, b| a.when.cmp(&b.when));
        let about = &thread["snippet"];
        let all = number(&about["totalReplyCount"]).unwrap_or(0);
        comment(video, &about["topLevelComment"], replies, all)
    };
    let list = told["items"].as_array()?.iter().filter_map(thread).collect();
    Some(Given { list, is_more: told["nextPageToken"].is_string() })
}

/// Reads YouTube. Nothing here can publish, answer, change or delete.
pub struct Reading {
    accounts: Accounts,
    settings: Settings,
    http: reqwest::Client,
    /// Why the login of this time is not used.
    refused: Mutex<Option<(SystemTime, NoNumbers)>>,
}

impl Reading {
    pub(crate) fn new(
        accounts: Option<PathBuf>,
        settings: Settings,
        http: reqwest::Client,
    ) -> Self {
        Self { accounts: Accounts::new(accounts), settings, http, refused: Mutex::default() }
    }

    /// How it stands with the login.
    #[must_use]
    pub fn login(&self) -> Login {
        let Some((_, written)) = self.accounts.read_file::<Google>(LOGIN) else {
            return Login::None;
        };
        let refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        match *refused {
            Some((at, why)) if at == written => Login::Refused(why.words().into()),
            _ => Login::Ready,
        }
    }

    /// Whether the application at Google is there. A login that works may be replaced too: that harms
    /// nothing, and it is the way out of a wrong channel.
    #[must_use]
    pub fn can_connect(&self) -> bool {
        self.accounts.folder().is_some_and(|folder| google_login::application(folder).is_ok())
    }

    pub(crate) fn begin_connect(&self, redirect: String) -> Result<GoogleLogin, NotConnected> {
        let folder = self.accounts.folder().unwrap_or(Path::new(""));
        GoogleLogin::with(Purpose::Read, folder, redirect, self.settings.clone())
            .map_err(|error| NotConnected::File(std::io::Error::other(error)))
    }

    pub(crate) async fn connect(
        &self,
        login: &GoogleLogin,
        state: &str,
        code: &str,
    ) -> Result<(), NotConnected> {
        let account = login.obtain(state, code).await.map_err(NotConnected::Login)?;
        // One without a channel has no numbers. Whatever else goes wrong here the page says later.
        if self.with(&account).await.err() == Some(NoNumbers::NoChannel) {
            return Err(NotConnected::Login(Trouble::new(Why::NoChannel, "there is no channel")));
        }
        self.accounts.keep_file(login.file(), &account).map_err(NotConnected::File)
    }

    /// Only whether this login has a channel.
    async fn with(&self, account: &Google) -> Result<(), NoNumbers> {
        let secrets = Secrets::default();
        self.session(&secrets, account).await?.channel().await.map(|_| ())
    }

    /// A session whose permissions were asked for and are neither more nor less than they should be.
    async fn session<'a>(
        &'a self,
        secrets: &'a Secrets,
        account: &Google,
    ) -> Result<Session<'a>, NoNumbers> {
        for secret in [&account.client_secret, &account.refresh_token] {
            secrets.add(secret);
        }
        let tools = Tools { http: &self.http, settings: &self.settings, secrets };
        let mut session = Session { tools, token: String::new() };
        let silent = |trouble: Trouble| {
            session.log(&trouble.answer);
            match trouble.why {
                Why::TooMuch => NoNumbers::TooMuch,
                Why::TooLittle => NoNumbers::TooLittle,
                _ => NoNumbers::Silent,
            }
        };
        let request = self.http.post(format!("{}/token", self.settings.google_login)).form(&[
            ("client_id", &*account.client_id),
            ("client_secret", &account.client_secret),
            ("refresh_token", &account.refresh_token),
            ("grant_type", "refresh_token"),
        ]);
        let answer = send(request, SHORT).await.map_err(silent)?;
        let told = answer.json();
        let Some(token) = told["access_token"].as_str().filter(|_| answer.is_good()) else {
            session.log(&answer.told());
            let is_over = OVER.iter().any(|over| told["error"] == *over);
            return Err(if is_over { NoNumbers::Over } else { NoNumbers::Silent });
        };
        secrets.add(token);
        check(tools, token).await.map_err(silent)?;
        session.token = token.into();
        Ok(session)
    }

    /// Reads the present numbers of these videos and all their days.
    ///
    /// # Errors
    /// When there is no login, or YouTube gives no numbers at all. When only the days of a video
    /// could not be read, it is among the videos with the reason.
    pub async fn read(&self, videos: &[String]) -> Result<Read, NoNumbers> {
        let login = self.accounts.read_file::<Google>(LOGIN);
        let (account, written) = login.ok_or(NoNumbers::Over)?;
        let result = self.read_with(&account, videos).await;
        let mut refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        match &result {
            Err(why) if why.is_about_login() => *refused = Some((written, *why)),
            // It says nothing about the login.
            Err(_) => {}
            Ok(_) => *refused = None,
        }
        result
    }

    async fn read_with(&self, account: &Google, ids: &[String]) -> Result<Read, NoNumbers> {
        let secrets = Secrets::default();
        let session = self.session(&secrets, account).await?;
        let channel = session.channel().await?;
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

    /// The newest public comments of a video. Whatever they say goes to nobody but the caller.
    pub async fn comments(&self, video: &str) -> Comments {
        let Some((Key { key }, _)) = self.accounts.read_file::<Key>(KEY) else {
            return Comments::NoKey;
        };
        let secrets = Secrets::default();
        secrets.add(&key);
        let Ok(mut key) = HeaderValue::from_str(key.trim()) else { return Comments::BadKey };
        key.set_sensitive(true);
        let most = COMMENTS.to_string();
        let at = format!("{}/youtube/v3/commentThreads", self.settings.youtube_data);
        let request = self.http.get(at).header("x-goog-api-key", key).query(&[
            ("part", "snippet,replies"),
            ("videoId", video),
            ("order", "time"),
            ("textFormat", "plainText"),
            ("maxResults", &most),
        ]);
        // Of a good answer nothing is written to the log: these are the words of strangers.
        match send(request, SHORT).await {
            Ok(answer) if answer.is_good() => {
                comments(video, &answer.json()).map_or(Comments::Silent, Comments::Given)
            }
            Ok(answer) => {
                let told = secrets.clean(&answer.told());
                tracing::warn!(told, "YouTube has not given the comments");
                no_comments(&answer)
            }
            Err(trouble) => {
                let told = secrets.clean(&trouble.answer);
                tracing::warn!(told, "YouTube has not given the comments");
                Comments::Silent
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn error(status: u16, body: &Value) -> Answer {
        Answer::for_test(status, &[], &body.to_string())
    }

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

    #[test]
    fn what_google_says_is_told_apart() {
        let because = |reason: &str| json!({ "error": { "errors": [{ "reason": reason }] } });
        let in_details = |reason: &str| {
            json!({ "error": { "status": "PERMISSION_DENIED",
            "errors": [{ "reason": "forbidden" }], "details": [{ "reason": reason }] } })
        };
        for (body, numbers, comments) in [
            (because("quotaExceeded"), NoNumbers::Quota, Comments::Quota),
            (because("accessNotConfigured"), NoNumbers::NotEnabled, Comments::NotEnabled),
            (in_details("SERVICE_DISABLED"), NoNumbers::NotEnabled, Comments::NotEnabled),
            (because("youtubeSignupRequired"), NoNumbers::NoChannel, Comments::Silent),
            (because("commentsDisabled"), NoNumbers::Silent, Comments::Off),
            (because("videoNotFound"), NoNumbers::Silent, Comments::Hidden),
            (because("forbidden"), NoNumbers::Silent, Comments::Hidden),
            (in_details("API_KEY_SERVICE_BLOCKED"), NoNumbers::Silent, Comments::BadKey),
            (because("keyInvalid"), NoNumbers::Silent, Comments::BadKey),
            // This one passes in a moment.
            (because("rateLimitExceeded"), NoNumbers::Silent, Comments::Silent),
            (json!("x"), NoNumbers::Silent, Comments::Silent),
        ] {
            let answer = error(403, &body);
            assert_eq!(NoNumbers::from(&answer), numbers, "{body}");
            assert_eq!(no_comments(&answer), comments, "{body}");
        }
    }

    #[test]
    fn a_comment_has_a_link_that_opens_it() {
        let one = |id: &str, when: &str| {
            json!({ "id": id, "snippet": { "authorDisplayName": "@a",
            "textDisplay": "<b>x</b>", "publishedAt": when, "likeCount": 2 } })
        };
        let told = json!({ "nextPageToken": "x", "items": [{
            "snippet": { "topLevelComment": one("Ug&x", "2026-12-02T00:00:00Z"), "totalReplyCount": 3 },
            "replies": { "comments": [one("Ug.2", "2026-12-04T00:00:00Z"),
                one("Ug.1", "2026-12-03T00:00:00Z")] } }] });
        let given = comments("vid", &told).unwrap();
        let first = &given.list[0];
        assert_eq!(first.link, "https://www.youtube.com/watch?v=vid&lc=Ug%26x");
        assert_eq!((&*first.text, first.likes), ("<b>x</b>", Some(2)));
        assert_eq!(first.replies[0].link, "https://www.youtube.com/watch?v=vid&lc=Ug.1");
        assert!(given.is_more && first.has_more_replies && !first.replies[0].has_more_replies);
        assert_eq!(comments("vid", &json!({})), None);
    }
}
