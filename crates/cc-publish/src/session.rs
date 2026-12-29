//! A login to YouTube that does not publish, with its own file and its own few permissions, and what
//! every question asked with it has in common. What is asked is in `reading` and `comments`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use cc_core::api::Purpose;
use cc_core::stats::Login;
use serde_json::Value;

use crate::accounts::{Accounts, Google};
use crate::http::{Answer, SHORT, ask, send};
use crate::permissions::{Permissions, listed};
use crate::proof::{Trouble, Why};
use crate::secrets::Secrets;
use crate::youtube::OVER;
use crate::{GoogleLogin, NotConnected, Settings, Tools, google_login};

/// Why YouTube has not told what it was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoAnswer {
    /// The login does not count any more, or there is none.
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

impl NoAnswer {
    /// For the person at the page.
    #[must_use]
    pub fn words(self, purpose: Purpose) -> String {
        let (login, what) = match purpose {
            Purpose::Publish => ("na nahrávanie", "Odpoveď"),
            Purpose::Read => ("na čítanie štatistík", "Štatistiky"),
            Purpose::Comment => ("ku komentárom", "Komentáre"),
        };
        match self {
            Self::Over => {
                format!("Prihlásenie {login} vypršalo alebo ho niekto zrušil. Pripojte ho znova.")
            }
            Self::TooMuch => format!(
                "Prihlásenie {login} smie viac, než treba, preto sa nepoužije. Pripojte ho znova."
            ),
            Self::TooLittle => format!(
                "Prihláseniu {login} chýba povolenie. Pripojte ho znova a na stránke Google zaškrtnite všetko, o čo žiada."
            ),
            Self::NoChannel => {
                "Pripojený účet Google nemá na YouTube kanál. Pripojte ten, ktorý kanál má.".into()
            }
            Self::Quota => format!(
                "YouTube dovolí za deň iba určitý počet otázok a ten sa už minul. {what} budú znova po 9. hodine ráno."
            ),
            Self::NotEnabled => {
                "Služba YouTube ešte nie je v Google zapnutá. Musí sa na to pozrieť technik.".into()
            }
            Self::Silent => format!("{what} teraz YouTube neposlal. Skúste to o chvíľu znova."),
        }
    }

    /// Nothing but another login helps.
    #[must_use]
    pub const fn is_about_login(self) -> bool {
        matches!(self, Self::Over | Self::TooMuch | Self::TooLittle | Self::NoChannel)
    }
}

/// The words with which Google says what is wrong. Some come in `errors`, some in `details`:
/// <https://developers.google.com/youtube/v3/docs/errors>.
pub struct Reasons(Vec<String>);

impl Reasons {
    pub fn of(answer: &Answer) -> Self {
        let told = answer.json();
        let error = &told["error"];
        let lists = ["errors", "details"].into_iter().filter_map(|name| error[name].as_array());
        let named = lists.flatten().map(|one| &one["reason"]);
        Self(named.filter_map(Value::as_str).map(Into::into).collect())
    }

    pub fn has(&self, all: &[&str]) -> bool {
        self.0.iter().any(|one| all.contains(&one.as_str()))
    }
}

impl std::fmt::Display for Reasons {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.join(", "))
    }
}

impl From<&Reasons> for NoAnswer {
    fn from(reasons: &Reasons) -> Self {
        if reasons.has(&["quotaExceeded", "dailyLimitExceeded"]) {
            Self::Quota
        } else if reasons.has(&["accessNotConfigured", "SERVICE_DISABLED"]) {
            Self::NotEnabled
        } else if reasons.has(&["youtubeSignupRequired"]) {
            Self::NoChannel
        } else {
            Self::Silent
        }
    }
}

/// What the token may do; see `youtube::check`, which asks the same about the login that publishes.
pub async fn check(tools: Tools<'_>, token: &str, may: &Permissions) -> Result<(), Trouble> {
    let at = format!("{}/tokeninfo", tools.settings.google_login);
    let answer = ask(tools.http.post(at).form(&[("access_token", token)])).await?;
    may.check(&listed(answer.json()["scope"].as_str().unwrap_or_default()))
}

/// A number, which the Data API writes as a text.
pub fn number(value: &Value) -> Option<i64> {
    // A report may write a whole number as 12.0.
    #[allow(clippy::cast_possible_truncation)]
    let rounded = || value.as_f64().map(|number| number.round() as i64);
    value.as_str().map_or_else(|| value.as_i64().or_else(rounded), |text| text.parse().ok())
}

/// What Google has said about the login itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grant {
    Valid,
    /// `invalid_grant`: it was taken away or has run out. No other fault says that.
    Revoked,
}

impl Grant {
    fn of(is_good: bool, told: &Value) -> Option<Self> {
        if is_good && told["access_token"].is_string() {
            Some(Self::Valid)
        } else {
            (!is_good && told["error"] == "invalid_grant").then_some(Self::Revoked)
        }
    }
}

/// Whose login it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel {
    pub id: String,
    pub title: String,
}

/// A login in use. Its permissions were asked for and are neither more nor less than they should be.
pub struct Session<'a> {
    pub tools: Tools<'a>,
    pub token: String,
}

impl Session<'_> {
    /// A question that changes nothing. Of a good answer nothing is written to the log: there may be
    /// the words of strangers in it.
    pub async fn get(
        &self,
        at: String,
        query: &[(&str, &str)],
    ) -> Result<Value, (NoAnswer, Option<Reasons>)> {
        let request = self.tools.http.get(at).query(query).bearer_auth(&self.token);
        match send(request, SHORT).await {
            Ok(answer) if answer.is_good() => Ok(answer.json()),
            Ok(answer) => {
                self.log(&answer.told());
                let reasons = Reasons::of(&answer);
                Err((NoAnswer::from(&reasons), Some(reasons)))
            }
            Err(trouble) => {
                self.log(&trouble.answer);
                Err((NoAnswer::Silent, None))
            }
        }
    }

    pub fn log(&self, told: &str) {
        let told = self.tools.secrets.clean(told);
        tracing::warn!(told, "YouTube has not told what it was asked");
    }

    /// <https://developers.google.com/youtube/v3/docs/channels/list>
    pub async fn channel(&self) -> Result<Channel, NoAnswer> {
        let at = format!("{}/youtube/v3/channels", self.tools.settings.youtube_data);
        let told = self.get(at, &[("part", "snippet"), ("mine", "true")]).await;
        let told = told.map_err(|(why, _)| why)?;
        let Some(channel) = told["items"].as_array().and_then(|all| all.first()) else {
            // An answer of its own kind without a channel says that there is none.
            let is_whole = told["kind"] == "youtube#channelListResponse";
            return Err(if is_whole { NoAnswer::NoChannel } else { NoAnswer::Silent });
        };
        let text = |value: &Value| value.as_str().map(ToOwned::to_owned);
        let (id, title) = (text(&channel["id"]), text(&channel["snippet"]["title"]));
        let id = id.ok_or(NoAnswer::Silent)?;
        Ok(Channel { title: title.unwrap_or_else(|| id.clone()), id })
    }
}

/// One of the logins that do not publish.
pub struct OwnLogin {
    purpose: Purpose,
    accounts: Accounts,
    pub settings: Settings,
    http: reqwest::Client,
    /// Why the login of this time is not used.
    refused: Mutex<Option<(SystemTime, NoAnswer)>>,
    /// What Google has said last about the login, until somebody takes it.
    grant: Mutex<Option<Grant>>,
}

impl OwnLogin {
    pub fn new(
        purpose: Purpose,
        accounts: Option<PathBuf>,
        settings: Settings,
        http: reqwest::Client,
    ) -> Self {
        let accounts = Accounts::new(accounts);
        Self {
            purpose,
            accounts,
            settings,
            http,
            refused: Mutex::default(),
            grant: Mutex::default(),
        }
    }

    const fn file(&self) -> &'static str {
        google_login::of(self.purpose).0
    }

    pub fn login(&self) -> Login {
        let Some((_, written)) = self.accounts.read_file::<Google>(self.file()) else {
            return Login::None;
        };
        let refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        match *refused {
            Some((at, why)) if at == written => Login::Refused(why.words(self.purpose)),
            _ => Login::Ready,
        }
    }

    /// What Google has said about the login since this was asked last. Nothing when it was not asked,
    /// or has not answered.
    pub fn take_grant(&self) -> Option<Grant> {
        self.grant.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    pub fn written(&self) -> Option<SystemTime> {
        self.accounts.written_file(self.file())
    }

    /// A login that works may be replaced too: nothing goes out by itself with it, and it is the way
    /// out of a wrong channel.
    pub fn can_connect(&self) -> bool {
        self.accounts.folder().is_some_and(|folder| google_login::application(folder).is_ok())
    }

    pub fn begin_connect(&self, redirect: String) -> Result<GoogleLogin, NotConnected> {
        let folder = self.accounts.folder().unwrap_or(Path::new(""));
        GoogleLogin::with(self.purpose, folder, redirect, self.settings.clone())
            .map_err(|error| NotConnected::File(std::io::Error::other(error)))
    }

    pub async fn connect(
        &self,
        login: &GoogleLogin,
        state: &str,
        code: &str,
    ) -> Result<(), NotConnected> {
        let account = login.obtain(state, code).await.map_err(NotConnected::Login)?;
        let secrets = Secrets::default();
        let channel = async { self.session(&secrets, &account).await?.channel().await };
        // Without a channel there is nothing to ask for. Any other fault the page tells later.
        if channel.await.err() == Some(NoAnswer::NoChannel) {
            return Err(NotConnected::Login(Trouble::new(Why::NoChannel, "there is no channel")));
        }
        self.accounts.keep_file(self.file(), &account).map_err(NotConnected::File)
    }

    /// Opens the login and says whose it is, and remembers one that is not to be used.
    pub async fn open<'a>(
        &'a self,
        secrets: &'a Secrets,
    ) -> Result<(Session<'a>, Channel), NoAnswer> {
        let login = self.accounts.read_file::<Google>(self.file());
        let (account, written) = login.ok_or(NoAnswer::Over)?;
        let open = async {
            let session = self.session(secrets, &account).await?;
            let channel = session.channel().await?;
            Ok((session, channel))
        };
        let result: Result<_, NoAnswer> = open.await;
        let mut refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        match &result {
            Err(why) if why.is_about_login() => *refused = Some((written, *why)),
            // It says nothing about the login.
            Err(_) => {}
            Ok(_) => *refused = None,
        }
        result
    }

    async fn session<'a>(
        &'a self,
        secrets: &'a Secrets,
        account: &Google,
    ) -> Result<Session<'a>, NoAnswer> {
        for secret in [&account.client_secret, &account.refresh_token] {
            secrets.add(secret);
        }
        let tools = Tools { http: &self.http, settings: &self.settings, secrets };
        let mut session = Session { tools, token: String::new() };
        let silent = |trouble: Trouble| {
            session.log(&trouble.answer);
            match trouble.why {
                Why::TooMuch => NoAnswer::TooMuch,
                Why::TooLittle => NoAnswer::TooLittle,
                _ => NoAnswer::Silent,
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
        if let Some(grant) = Grant::of(answer.is_good(), &told) {
            *self.grant.lock().unwrap_or_else(PoisonError::into_inner) = Some(grant);
        }
        let Some(token) = told["access_token"].as_str().filter(|_| answer.is_good()) else {
            session.log(&answer.told());
            let is_over = OVER.iter().any(|over| told["error"] == *over);
            return Err(if is_over { NoAnswer::Over } else { NoAnswer::Silent });
        };
        secrets.add(token);
        check(tools, token, google_login::of(self.purpose).1).await.map_err(silent)?;
        session.token = token.into();
        Ok(session)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_one_word_says_that_a_login_was_taken_away() {
        assert_eq!(Grant::of(true, &json!({ "access_token": "x" })), Some(Grant::Valid));
        assert_eq!(Grant::of(false, &json!({ "error": "invalid_grant" })), Some(Grant::Revoked));
        for told in [json!({ "error": "invalid_client" }), json!({ "error": {} }), Value::Null] {
            assert_eq!(Grant::of(false, &told), None);
        }
        assert_eq!(Grant::of(true, &Value::Null), None);
    }

    #[test]
    fn what_google_says_is_told_apart() {
        let because = |reason: &str| json!({ "error": { "errors": [{ "reason": reason }] } });
        let detail = json!({ "error": { "errors": [{ "reason": "forbidden" }],
            "details": [{ "reason": "SERVICE_DISABLED" }] } });
        for (body, why) in [
            (because("quotaExceeded"), NoAnswer::Quota),
            (because("accessNotConfigured"), NoAnswer::NotEnabled),
            (detail, NoAnswer::NotEnabled),
            (because("youtubeSignupRequired"), NoAnswer::NoChannel),
            // This one passes in a moment.
            (because("rateLimitExceeded"), NoAnswer::Silent),
            (json!("x"), NoAnswer::Silent),
        ] {
            let reasons = Reasons::of(&Answer::for_test(403, &[], &body.to_string()));
            assert_eq!(NoAnswer::from(&reasons), why, "{body}");
        }
    }
}
