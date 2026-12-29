//! <https://developers.google.com/youtube/v3/guides/using_resumable_upload_protocol>
//! and <https://developers.google.com/youtube/v3/docs/videos/insert>, read on 28.12.2026.
//!
//! There is no kind "Short" to ask for: a vertical video of at most three minutes is one,
//! <https://support.google.com/youtube/answer/15424877>.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use cc_core::Text;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE};
use serde_json::json;

use crate::accounts::Google;
use crate::http::{Answer, LONG, SHORT, ask, send};
use crate::permissions::{self, listed};
use crate::proof::{Before, Count, Failure, NotOut, Trouble, Why};
use crate::video::Gate;
use crate::{Done, Keep, Look, Note, Publish, Tools, Video, kept, untouched};

/// So far apart two counts of the bytes have to be the same.
const APART: Duration = Duration::from_secs(60);

/// How often it goes on after a break.
const TRIES: u32 = 6;

/// The login is over, or the application that it belongs to:
/// <https://developers.google.com/identity/protocols/oauth2/web-server#error-codes-refreshing>.
/// Anything else, such as too many questions, may be good again later.
pub const OVER: [&str; 4] =
    ["invalid_grant", "invalid_client", "deleted_client", "unauthorized_client"];

pub struct Youtube<'a> {
    tools: Tools<'a>,
    account: Google,
    written: SystemTime,
    /// The first of the counts that were the same.
    seen: Mutex<Option<Count>>,
}

/// What the address of an upload says about it.
enum HowFar {
    Finished(Answer),
    Has(Count),
    /// A refusal, a fault, or nothing at all.
    Else(Trouble),
}

/// What the token may do. <https://cloud.google.com/docs/authentication/token-types> shows the
/// question, and <https://developers.google.com/identity/openid-connect/reference> that it may be
/// a POST, which keeps the token out of the address.
pub async fn check(tools: Tools<'_>, token: &str) -> Result<(), Trouble> {
    let at = format!("{}/tokeninfo", tools.settings.google_login);
    let answer = ask(tools.http.post(at).form(&[("access_token", token)])).await?;
    permissions::YOUTUBE.check(&listed(answer.json()["scope"].as_str().unwrap_or_default()))
}

impl<'a> Youtube<'a> {
    pub fn new(tools: Tools<'a>, account: Google, written: SystemTime) -> Self {
        for secret in [&account.client_secret, &account.refresh_token] {
            tools.secrets.add(secret);
        }
        Self { tools, account, written, seen: Mutex::default() }
    }

    /// Begins an upload. The answer is the address that takes the bytes. Who has it can go on with
    /// the upload, so it is a secret.
    async fn begin(&self, token: &str, text: &Text, size: u64) -> Result<String, Trouble> {
        let settings = self.tools.settings;
        let about = json!({
            "snippet": { "title": text.title, "description": text.text },
            "status": {
                "privacyStatus": settings.youtube_privacy,
                "selfDeclaredMadeForKids": false,
            },
        });
        let request = self
            .tools
            .http
            .post(format!("{}/upload/youtube/v3/videos", settings.youtube))
            .query(&[("uploadType", "resumable"), ("part", "snippet,status")])
            .bearer_auth(token)
            .header("X-Upload-Content-Length", size)
            .header("X-Upload-Content-Type", "video/mp4")
            .json(&about);
        let answer = ask(request).await?;
        let place = answer.header("location");
        let place = place.ok_or_else(|| Trouble::new(Why::Refused, "no address for the video"))?;
        self.tools.secrets.add(place);
        Ok(place.into())
    }

    async fn how_far(&self, token: &str, place: &str, size: u64) -> HowFar {
        let request = self
            .tools
            .http
            .put(place)
            .bearer_auth(token)
            .header(CONTENT_LENGTH, 0)
            .header(CONTENT_RANGE, format!("bytes */{size}"));
        match send(request, SHORT).await {
            Ok(answer) if answer.is_good() => HowFar::Finished(answer),
            Ok(answer) => match Count::read(&answer, size) {
                Some(count) => HowFar::Has(count),
                None => HowFar::Else(answer.trouble()),
            },
            Err(trouble) => HowFar::Else(trouble),
        }
    }

    /// One attempt to send the video from `from` on. The proof comes back when the last piece has
    /// not left.
    async fn put(
        &self,
        before: Option<Before>,
        token: &str,
        place: &str,
        video: &Video,
        from: u64,
    ) -> (Option<Before>, Result<Answer, Trouble>) {
        let size = video.size();
        let request = self
            .tools
            .http
            .put(place)
            .bearer_auth(token)
            .header(CONTENT_TYPE, "video/mp4")
            .header(CONTENT_RANGE, format!("bytes {from}-{}/{size}", size - 1));
        let gate = Gate::new(before);
        let sent = send(video.put_into(request, from, size - from, &gate), LONG).await;
        (gate.take_back(), sent)
    }

    /// The end of a press that has not worked. Without the proof the upload itself is asked.
    async fn give_up(
        &self,
        before: Option<Before>,
        token: &str,
        place: &str,
        trouble: Trouble,
    ) -> Result<Done, Failure> {
        match before {
            Some(before) => Err(before.failure(trouble)),
            None => self.look(token, place, trouble.answer).await,
        }
    }
}

fn done(answer: &Answer) -> Result<Done, NotOut> {
    if let Some(not_out) = NotOut::youtube(answer) {
        return Err(not_out);
    }
    let video = answer.json();
    let is_public = video["status"]["privacyStatus"].as_str().is_none_or(|p| p == "public");
    Ok(Done {
        link: video["id"].as_str().map(|id| format!("https://www.youtube.com/shorts/{id}")),
        note: (!is_public).then_some(Note::NotPublic),
        answer: answer.told(),
    })
}

impl Publish for Youtube<'_> {
    const PACE: (Duration, usize) = (Duration::from_secs(20), 15);

    fn tools(&self) -> Tools<'_> {
        self.tools
    }

    fn written(&self) -> SystemTime {
        self.written
    }

    /// <https://developers.google.com/identity/protocols/oauth2/web-server#offline>
    async fn token(&self) -> Result<String, Trouble> {
        let at = format!("{}/token", self.tools.settings.google_login);
        let request = self.tools.http.post(at).form(&[
            ("client_id", &*self.account.client_id),
            ("client_secret", &self.account.client_secret),
            ("refresh_token", &self.account.refresh_token),
            ("grant_type", "refresh_token"),
        ]);
        let answer = send(request, SHORT).await?;
        if answer.is_broken() {
            return Err(answer.trouble());
        }
        let told = answer.json();
        let token = told["access_token"].as_str().filter(|_| answer.is_good());
        let token = token.ok_or_else(|| Trouble {
            is_over: OVER.iter().any(|over| told["error"] == *over),
            ..Trouble::new(Why::Login, answer.told())
        })?;
        self.tools.secrets.add(token);
        check(self.tools, token).await?;
        Ok(token.into())
    }

    async fn publish(
        &self,
        before: Before,
        token: &str,
        video: &Video,
        text: &Text,
        keep: Keep<'_>,
    ) -> Result<Done, Failure> {
        let size = video.size();
        let begun = async {
            let address = self.begin(token, text, size).await?;
            // The last byte puts it out.
            let place = format!("{size} {address}");
            kept(keep, &place)?;
            Ok((address, place))
        };
        let (address, place) = match begun.await {
            Ok(begun) => begun,
            Err(trouble) => return Err(before.failure(trouble)),
        };

        let mut before = Some(before);
        let mut from = 0;
        let mut last = Trouble::new(Why::Unreachable, "");
        for attempt in 0..TRIES {
            if attempt > 0 {
                let wait = self.tools.settings.wait(Duration::from_secs(2));
                tokio::time::sleep(wait * 2_u32.pow(attempt - 1)).await;
                match self.how_far(token, &address, size).await {
                    HowFar::Finished(answer) => return Ok(done(&answer)?),
                    // There is nothing left to send: only to ask again. And if it says so although our
                    // last piece is still here, the proof is worth nothing.
                    HowFar::Has(count) if count.is_whole() => {
                        before = None;
                        last = Trouble::new(Why::Unreachable, "it has every byte");
                        continue;
                    }
                    HowFar::Has(count) => from = count.bytes(),
                    HowFar::Else(trouble) if trouble.why == Why::Unreachable => {
                        last = trouble;
                        continue;
                    }
                    // Also 404, an upload that is over: it may have been finished before.
                    HowFar::Else(trouble) => {
                        return self.give_up(before, token, &place, trouble).await;
                    }
                }
            }
            if let Err(trouble) = untouched(video) {
                return self.give_up(before, token, &place, trouble).await;
            }
            let (still, sent) = self.put(before.take(), token, &address, video, from).await;
            before = still;
            last = match sent {
                Ok(answer) if answer.is_good() => return Ok(done(&answer)?),
                Ok(answer) if answer.status() == 308 || answer.is_broken() => answer.trouble(),
                Ok(answer) => {
                    return self.give_up(before, token, &place, answer.trouble()).await;
                }
                Err(trouble) => trouble,
            };
            let last = self.tools.secrets.clean(&last.answer);
            tracing::warn!(attempt, last, "the upload to YouTube broke off");
        }
        self.give_up(before, token, &place, last).await
    }

    async fn look_once(&self, token: &str, place: &str) -> Look {
        let parts = place.split_once(' ').and_then(|(size, at)| Some((size.parse().ok()?, at)));
        let Some((size, at)) = parts else {
            return Look::Open("the address of the upload is not known".into());
        };
        self.tools.secrets.add(at);
        let count = match self.how_far(token, at, size).await {
            HowFar::Finished(answer) => return done(&answer).map_or_else(Look::Not, Look::Out),
            HowFar::Has(count) => count,
            HowFar::Else(trouble) => return trouble.into(),
        };
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let apart = self.tools.settings.wait(APART);
        if let Some(first) = &*seen
            && let Some(not_out) = NotOut::youtube_stands_still(first, &count, apart)
        {
            return Look::Not(not_out);
        }
        let told = format!("{} of {size} bytes", count.bytes());
        // The first of those that are the same stays, so that the time runs from it.
        if !seen.as_ref().is_some_and(|first| first.is_as(&count)) {
            *seen = Some(count);
        }
        Look::Open(told)
    }
}
