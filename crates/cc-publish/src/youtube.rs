//! <https://developers.google.com/youtube/v3/guides/using_resumable_upload_protocol>
//! and <https://developers.google.com/youtube/v3/docs/videos/insert>, read on 28.12.2026.
//!
//! There is no kind "Short" to ask for: a vertical video of at most three minutes is one,
//! <https://support.google.com/youtube/answer/15424877>.

use std::path::Path;
use std::time::Duration;

use cc_core::Text;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, LOCATION, RANGE};
use serde_json::json;

use crate::accounts::Google;
use crate::http::{Answer, LONG, SHORT, Silence, ask, send, size, with_part};
use crate::{Done, Failure, Note, Publish, Settings, Why};

/// How often it goes on after a break.
const TRIES: u32 = 6;

pub struct Youtube<'a> {
    pub http: &'a reqwest::Client,
    pub settings: &'a Settings,
    pub account: Google,
}

impl Youtube<'_> {
    /// <https://developers.google.com/identity/protocols/oauth2/web-server#offline>
    async fn token(&self) -> Result<String, Failure> {
        let request = self.http.post(format!("{}/token", self.settings.google_login)).form(&[
            ("client_id", &*self.account.client_id),
            ("client_secret", &self.account.client_secret),
            ("refresh_token", &self.account.refresh_token),
            ("grant_type", "refresh_token"),
        ]);
        let answer = send(request, SHORT).await.map_err(Silence::failure)?;
        if answer.is_broken() {
            return Err(answer.failure());
        }
        match answer.json()["access_token"].as_str() {
            Some(token) if answer.is_good() => Ok(token.into()),
            // Not `told`: a good answer without a token is odd, but may hold another secret.
            _ => {
                let error = answer.json()["error"].as_str().unwrap_or("no token").to_owned();
                Err(Failure::certain(Why::Login, format!("HTTP {}: {error}", answer.status)))
            }
        }
    }

    /// Begins an upload. The answer is the address that takes the bytes.
    async fn begin(&self, token: &str, text: &Text, size: u64) -> Result<String, Failure> {
        let about = json!({
            "snippet": { "title": text.title, "description": text.text },
            "status": {
                "privacyStatus": self.settings.youtube_privacy,
                "selfDeclaredMadeForKids": false,
            },
        });
        let request = self
            .http
            .post(format!("{}/upload/youtube/v3/videos", self.settings.youtube))
            .query(&[("uploadType", "resumable"), ("part", "snippet,status")])
            .bearer_auth(token)
            .header("X-Upload-Content-Length", size)
            .header("X-Upload-Content-Type", "video/mp4")
            .json(&about);
        let answer = ask(request).await?;
        let place = answer.headers.get(LOCATION).and_then(|place| place.to_str().ok());
        place
            .map(Into::into)
            .ok_or_else(|| Failure::certain(Why::Refused, "no address for the video"))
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
    async fn publish(&self, video: &Path, text: &Text) -> Result<Done, Failure> {
        let size = size(video).await?;
        let token = self.token().await?;
        let place = self.begin(&token, text, size).await?;

        let mut from = 0;
        // Whether all the bytes may have arrived with nobody telling us.
        let mut may_be_out = false;
        let mut last = String::new();
        for attempt in 0..TRIES {
            if attempt > 0 {
                let wait = self.settings.wait(Duration::from_secs(2));
                tokio::time::sleep(wait * 2_u32.pow(attempt - 1)).await;
                let how_far = self
                    .http
                    .put(&place)
                    .bearer_auth(&token)
                    .header(CONTENT_LENGTH, 0)
                    .header(CONTENT_RANGE, format!("bytes */{size}"));
                match send(how_far, SHORT).await {
                    Ok(answer) if answer.is_good() => return done(&answer),
                    Ok(answer) if answer.status == 308 => {
                        from = received(&answer);
                        // With every byte there it may be out any moment, and there is nothing
                        // left to send: only to ask again.
                        may_be_out = from >= size;
                        if may_be_out {
                            last = answer.told();
                            continue;
                        }
                    }
                    Ok(answer) if answer.is_broken() => {
                        last = answer.told();
                        continue;
                    }
                    // Also 404, an upload that is over: it may have been finished before.
                    Ok(answer) => {
                        let failure = answer.failure();
                        return Err(Failure { is_certain: !may_be_out, ..failure });
                    }
                    Err(silence) => {
                        last = silence.what;
                        continue;
                    }
                }
            }
            let request = self
                .http
                .put(&place)
                .bearer_auth(&token)
                .header(CONTENT_TYPE, "video/mp4")
                .header(CONTENT_RANGE, format!("bytes {from}-{}/{size}", size - 1));
            let request = with_part(request, video, from, size - from).await?;
            match send(request, LONG).await {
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
            tracing::warn!(attempt, last, "the upload to YouTube broke off");
        }
        if may_be_out {
            Err(Failure::unknown(last))
        } else {
            Err(Failure::certain(Why::Unreachable, last))
        }
    }
}
