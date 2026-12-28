//! The video goes into the inbox of the account, and a person writes the text and posts it in the
//! app; the call takes no text at all. Read on 28.12.2026:
//! - <https://developers.tiktok.com/doc/content-posting-api-reference-upload-video>
//! - <https://developers.tiktok.com/doc/content-posting-api-reference-send-video-file>
//! - <https://developers.tiktok.com/doc/content-posting-api-reference-get-video-status>

use std::path::Path;
use std::time::Duration;

use cc_core::Text;
use reqwest::header::{CONTENT_RANGE, CONTENT_TYPE};
use serde_json::{Value, json};

use crate::accounts::{self, Accounts};
use crate::http::{Answer, LONG, SHORT, Silence, send, size, with_part};
use crate::{Done, Failure, Note, Publish, Settings, Why};

/// The status may be asked for 30 times a minute.
const EVERY: Duration = Duration::from_secs(5);
const TIMES: usize = 60;

pub struct Tiktok<'a> {
    pub http: &'a reqwest::Client,
    pub settings: &'a Settings,
    pub accounts: &'a Accounts,
    pub account: accounts::Tiktok,
}

/// "Each chunk must be at least 5 MB and no larger than 64 MB", and the bytes that are left over
/// belong to the last one. `total_chunk_count` is the size divided by this, rounded down.
const CHUNK: u64 = 32_000_000;

/// How large a chunk is, and how many there are.
const fn chunks(size: u64) -> (u64, u64) {
    if size < 2 * CHUNK { (size, 1) } else { (CHUNK, size / CHUNK) }
}

/// "ok" is there with a good answer too.
fn good(answer: &Answer) -> Result<Value, Failure> {
    let mut told = answer.json();
    let code = told["error"]["code"].as_str().unwrap_or_default();
    if answer.is_good() && code == "ok" {
        return Ok(told["data"].take());
    }
    let mut failure = answer.failure();
    if matches!(code, "access_token_invalid" | "scope_not_authorized") {
        failure.why = Why::Login;
    }
    Err(failure)
}

impl Tiktok<'_> {
    /// Every use gives a new login and ends the old one, so the new one is written down first:
    /// <https://developers.tiktok.com/docs/en/oauth-refresh-a-user-access-token>
    async fn token(&self) -> Result<String, Failure> {
        let request = self.http.post(format!("{}/v2/oauth/token/", self.settings.tiktok)).form(&[
            ("client_key", &*self.account.client_key),
            ("client_secret", &self.account.client_secret),
            ("grant_type", "refresh_token"),
            ("refresh_token", &self.account.refresh_token),
        ]);
        let answer = send(request, SHORT).await.map_err(Silence::failure)?;
        if answer.is_broken() {
            return Err(answer.failure());
        }
        let told = answer.json();
        let (Some(access), Some(refresh)) =
            (told["access_token"].as_str(), told["refresh_token"].as_str())
        else {
            let error = told["error"].as_str().unwrap_or("no token");
            return Err(Failure::certain(Why::Login, format!("HTTP {}: {error}", answer.status)));
        };
        let new = accounts::Tiktok {
            client_key: self.account.client_key.clone(),
            client_secret: self.account.client_secret.clone(),
            refresh_token: refresh.into(),
        };
        if let Err(error) = self.accounts.keep_tiktok(&new) {
            tracing::error!(%error, "the new login of TikTok is lost, the account has to be connected again");
            return Err(Failure::certain(
                Why::Login,
                format!("the new login was not kept: {error}"),
            ));
        }
        Ok(access.into())
    }

    async fn ask(&self, token: &str, path: &str, body: &Value) -> Result<Value, Failure> {
        let request = self
            .http
            .post(format!("{}{path}", self.settings.tiktok))
            .bearer_auth(token)
            .header(CONTENT_TYPE, "application/json; charset=UTF-8")
            .body(body.to_string());
        good(&send(request, SHORT).await.map_err(Silence::failure)?)
    }
}

impl Publish for Tiktok<'_> {
    async fn publish(&self, video: &Path, _: &Text) -> Result<Done, Failure> {
        let size = size(video).await?;
        let token = self.token().await?;
        let (chunk, count) = chunks(size);

        let source = json!({ "source_info": {
            "source": "FILE_UPLOAD",
            "video_size": size,
            "chunk_size": chunk,
            "total_chunk_count": count,
        }});
        let begun = self.ask(&token, "/v2/post/publish/inbox/video/init/", &source).await?;
        let (Some(id), Some(place)) = (begun["publish_id"].as_str(), begun["upload_url"].as_str())
        else {
            return Err(Failure::certain(Why::Refused, "no address for the video"));
        };

        for number in 0..count {
            let from = number * chunk;
            let is_last = number + 1 == count;
            let length = if is_last { size - from } else { chunk };
            let request = self
                .http
                .put(place)
                .header(CONTENT_TYPE, "video/mp4")
                .header(CONTENT_RANGE, format!("bytes {from}-{}/{size}", from + length - 1));
            let request = with_part(request, video, from, length).await?;
            match send(request, LONG).await {
                Ok(answer) if answer.is_good() => {}
                // The last one may have arrived: the status below tells.
                Ok(answer) if is_last && answer.is_broken() => {}
                Err(silence) if is_last && !silence.is_unsent => {}
                Ok(answer) => return Err(answer.failure()),
                Err(silence) => return Err(silence.failure()),
            }
        }

        let mut last = String::new();
        for _ in 0..TIMES {
            tokio::time::sleep(self.settings.wait(EVERY)).await;
            let about = json!({ "publish_id": id });
            match self.ask(&token, "/v2/post/publish/status/fetch/", &about).await {
                Ok(told) => match told["status"].as_str() {
                    Some("SEND_TO_USER_INBOX") => {
                        let (note, answer) = (Some(Note::InInbox), told.to_string());
                        return Ok(Done { link: None, note, answer });
                    }
                    Some("PUBLISH_COMPLETE") => {
                        return Ok(Done { link: None, note: None, answer: told.to_string() });
                    }
                    Some("FAILED") => return Err(Failure::certain(Why::Refused, told.to_string())),
                    _ => last = told.to_string(),
                },
                Err(failure) => last = failure.answer,
            }
        }
        Err(Failure::unknown(last))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_are_as_tiktok_wants_them() {
        for size in [1, 4_999_999, 5_000_000, 63_999_999, 64_000_000, 118_763_389, 300_000_000] {
            let (chunk, count) = chunks(size);
            assert_eq!(count, size / chunk, "{size}");
            let last = size - chunk * (count - 1);
            assert!(chunk <= 64_000_000 && last <= 128_000_000, "{size}");
            assert!(count == 1 || chunk >= 5_000_000, "{size}");
            assert!(count > 1 || chunk == size, "{size}");
        }
    }
}
