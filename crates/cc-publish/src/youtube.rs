//! <https://developers.google.com/youtube/v3/guides/using_resumable_upload_protocol>
//! and <https://developers.google.com/youtube/v3/docs/videos/insert>, read on 28.12.2026.
//!
//! There is no kind "Short" to ask for: a vertical video of at most three minutes is one,
//! <https://support.google.com/youtube/answer/15424877>.

use std::time::Duration;

use cc_core::Text;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, LOCATION, RANGE};
use serde_json::json;

use crate::accounts::Google;
use crate::http::{Answer, LONG, SHORT, Silence, ask, send, with_part};
use crate::permissions::{self, listed};
use crate::{Done, Failure, Keep, Look, Note, Publish, Tools, Video, Why, kept, untouched};

/// How often it goes on after a break.
const TRIES: u32 = 6;

pub struct Youtube<'a> {
    tools: Tools<'a>,
    account: Google,
}

/// What the address of an upload says about it.
enum HowFar {
    Finished(Answer),
    Has(u64),
    Refused(Answer),
    Silent(String),
}

/// What the token may do. <https://cloud.google.com/docs/authentication/token-types> shows the
/// question, and <https://developers.google.com/identity/openid-connect/reference> that it may be
/// a POST, which keeps the token out of the address.
pub async fn check(tools: Tools<'_>, token: &str) -> Result<(), Failure> {
    let at = format!("{}/tokeninfo", tools.settings.google_login);
    let answer = ask(tools.http.post(at).form(&[("access_token", token)])).await?;
    permissions::YOUTUBE.check(&listed(answer.json()["scope"].as_str().unwrap_or_default()))
}

impl<'a> Youtube<'a> {
    pub fn new(tools: Tools<'a>, account: Google) -> Self {
        for secret in [&account.client_secret, &account.refresh_token] {
            tools.secrets.add(secret);
        }
        Self { tools, account }
    }

    /// Begins an upload. The answer is the address that takes the bytes. Who has it can go on with
    /// the upload, so it is a secret.
    async fn begin(&self, token: &str, text: &Text, size: u64) -> Result<String, Failure> {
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
        let place = answer.headers.get(LOCATION).and_then(|place| place.to_str().ok());
        let place =
            place.ok_or_else(|| Failure::certain(Why::Refused, "no address for the video"))?;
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
            Ok(answer) if answer.status == 308 => HowFar::Has(received(&answer)),
            Ok(answer) if answer.is_broken() => HowFar::Silent(answer.told()),
            Ok(answer) => HowFar::Refused(answer),
            Err(silence) => HowFar::Silent(silence.what),
        }
    }
}

/// How many bytes the service has: "Range: bytes=0-999" is a thousand, and no header is none.
fn received(answer: &Answer) -> u64 {
    let range = answer.headers.get(RANGE).and_then(|range| range.to_str().ok());
    let last = range.and_then(|range| range.rsplit('-').next()?.parse::<u64>().ok());
    last.map_or(0, |last| last + 1)
}

fn done(answer: &Answer) -> Result<Done, Failure> {
    let video = answer.json();
    let status = video["status"]["uploadStatus"].as_str().unwrap_or_default();
    if matches!(status, "failed" | "rejected") {
        return Err(Failure::certain(Why::Refused, answer.told()));
    }
    let id = video["id"].as_str();
    let is_public = video["status"]["privacyStatus"].as_str().is_none_or(|p| p == "public");
    Ok(Done {
        link: id.map(|id| format!("https://www.youtube.com/shorts/{id}")),
        note: (!is_public).then_some(Note::NotPublic),
        answer: answer.told(),
    })
}

impl Publish for Youtube<'_> {
    const PACE: (Duration, usize) = (Duration::from_secs(20), 15);

    fn tools(&self) -> Tools<'_> {
        self.tools
    }

    /// <https://developers.google.com/identity/protocols/oauth2/web-server#offline>
    async fn token(&self) -> Result<String, Failure> {
        let at = format!("{}/token", self.tools.settings.google_login);
        let request = self.tools.http.post(at).form(&[
            ("client_id", &*self.account.client_id),
            ("client_secret", &self.account.client_secret),
            ("refresh_token", &self.account.refresh_token),
            ("grant_type", "refresh_token"),
        ]);
        let answer = send(request, SHORT).await.map_err(Silence::failure)?;
        if answer.is_broken() {
            return Err(answer.failure());
        }
        let told = answer.json();
        let token = told["access_token"].as_str().filter(|_| answer.is_good());
        let token = token.ok_or_else(|| Failure::certain(Why::Login, answer.told()))?;
        self.tools.secrets.add(token);
        check(self.tools, token).await?;
        Ok(token.into())
    }

    async fn publish(
        &self,
        token: &str,
        video: &Video,
        text: &Text,
        keep: Keep<'_>,
    ) -> Result<Done, Failure> {
        let size = video.size();
        let place = self.begin(token, text, size).await?;
        // The last byte puts it out.
        kept(keep, &format!("{size} {place}"))?;
        untouched(video)?;

        let mut from = 0;
        // Whether all the bytes may have arrived with nobody telling us.
        let mut may_be_out = false;
        let mut last = String::new();
        for attempt in 0..TRIES {
            if attempt > 0 {
                let wait = self.tools.settings.wait(Duration::from_secs(2));
                tokio::time::sleep(wait * 2_u32.pow(attempt - 1)).await;
                match self.how_far(token, &place, size).await {
                    HowFar::Finished(answer) => return done(&answer),
                    // With every byte there it may be out any moment, and there is nothing left to
                    // send: only to ask again.
                    HowFar::Has(bytes) if bytes >= size => {
                        may_be_out = true;
                        last = "it has every byte".into();
                        continue;
                    }
                    HowFar::Has(bytes) => {
                        from = bytes;
                        may_be_out = false;
                    }
                    HowFar::Silent(what) => {
                        last = what;
                        continue;
                    }
                    // Also 404, an upload that is over: it may have been finished before.
                    HowFar::Refused(answer) => {
                        return Err(Failure { is_certain: !may_be_out, ..answer.failure() });
                    }
                }
            }
            let request = self
                .tools
                .http
                .put(&place)
                .bearer_auth(token)
                .header(CONTENT_TYPE, "video/mp4")
                .header(CONTENT_RANGE, format!("bytes {from}-{}/{size}", size - 1));
            match send(with_part(request, video, from, size - from), LONG).await {
                Ok(answer) if answer.is_good() => return done(&answer),
                Ok(answer) if answer.status == 308 => {
                    may_be_out = received(&answer) >= size;
                    last = answer.told();
                }
                Ok(answer) if answer.is_broken() => {
                    may_be_out = true;
                    last = answer.told();
                }
                Ok(answer) => return Err(answer.failure()),
                Err(silence) => {
                    may_be_out |= !silence.is_unsent;
                    last = silence.what;
                }
            }
            let last = self.tools.secrets.clean(&last);
            tracing::warn!(attempt, last, "the upload to YouTube broke off");
        }
        if may_be_out {
            Err(Failure::unknown(last))
        } else {
            Err(Failure::certain(Why::Unreachable, last))
        }
    }

    async fn look_once(&self, token: &str, place: &str) -> Look {
        let parts = place.split_once(' ').and_then(|(size, at)| Some((size.parse().ok()?, at)));
        let Some((size, at)) = parts else {
            return Look::Open("the address of the upload is not known".into());
        };
        self.tools.secrets.add(at);
        match self.how_far(token, at, size).await {
            HowFar::Finished(answer) => done(&answer).map_or_else(Look::Not, Look::Out),
            HowFar::Has(bytes) if bytes < size => Look::Not(Failure::certain(
                Why::Unreachable,
                format!("{bytes} of {size} bytes came"),
            )),
            HowFar::Has(_) => Look::Open("it has every byte".into()),
            HowFar::Refused(answer) => Look::Open(answer.told()),
            HowFar::Silent(what) => Look::Open(what),
        }
    }
}
