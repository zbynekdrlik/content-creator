//! The video goes into the inbox of the account, and a person writes the text and posts it in the
//! app; the call takes no text at all. Read on 28.12.2026:
//! - <https://developers.tiktok.com/doc/content-posting-api-reference-upload-video>
//! - <https://developers.tiktok.com/doc/content-posting-api-reference-send-video-file>
//! - <https://developers.tiktok.com/doc/content-posting-api-reference-get-video-status>

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use cc_core::{Service, Text};
use reqwest::header::{CONTENT_RANGE, CONTENT_TYPE};
use serde_json::{Value, json};

use crate::accounts::{self, Accounts};
use crate::http::{Answer, LONG, SHORT, send};
use crate::permissions::{self, listed};
use crate::proof::{Before, Failure, NotOut, Trouble, Why};
use crate::video::Gate;
use crate::{Done, Keep, Look, Note, Publish, Tools, Video, kept, untouched};

pub struct Tiktok<'a> {
    tools: Tools<'a>,
    accounts: &'a Accounts,
    account: accounts::Tiktok,
    /// When the login was written, by somebody or by us.
    written: Mutex<SystemTime>,
}

/// "Each chunk must be at least 5 MB and no larger than 64 MB", and the bytes that are left over
/// belong to the last one. `total_chunk_count` is the size divided by this, rounded down.
const CHUNK: u64 = 32_000_000;

/// How large a chunk is, and how many there are.
const fn chunks(size: u64) -> (u64, u64) {
    if size < 2 * CHUNK { (size, 1) } else { (CHUNK, size / CHUNK) }
}

/// "ok" is there with a good answer too.
fn good(answer: Answer) -> Result<Answer, Trouble> {
    let told = answer.json();
    let code = told["error"]["code"].as_str().unwrap_or_default();
    if answer.is_good() && code == "ok" {
        return Ok(answer);
    }
    let mut trouble = answer.trouble();
    if matches!(code, "access_token_invalid" | "scope_not_authorized") {
        trouble.why = Why::Login;
    }
    Err(trouble)
}

impl<'a> Tiktok<'a> {
    pub fn new(
        tools: Tools<'a>,
        accounts: &'a Accounts,
        account: accounts::Tiktok,
        written: SystemTime,
    ) -> Self {
        for secret in [&account.client_secret, &account.refresh_token] {
            tools.secrets.add(secret);
        }
        Self { tools, accounts, account, written: Mutex::new(written) }
    }

    async fn ask(&self, token: &str, path: &str, body: &Value) -> Result<Answer, Trouble> {
        let request = self
            .tools
            .http
            .post(format!("{}{path}", self.tools.settings.tiktok))
            .bearer_auth(token)
            .header(CONTENT_TYPE, "application/json; charset=UTF-8")
            .body(body.to_string());
        good(send(request, SHORT).await?)
    }

    /// Begins an upload: its number, and the address that takes the bytes.
    async fn begin(
        &self,
        token: &str,
        size: u64,
        keep: Keep<'_>,
    ) -> Result<(String, String), Trouble> {
        let (chunk, count) = chunks(size);
        let source = json!({ "source_info": {
            "source": "FILE_UPLOAD",
            "video_size": size,
            "chunk_size": chunk,
            "total_chunk_count": count,
        }});
        let begun = self.ask(token, "/v2/post/publish/inbox/video/init/", &source).await?.json();
        let text = |name: &str| begun["data"][name].as_str().map(ToOwned::to_owned);
        let (Some(id), Some(place)) = (text("publish_id"), text("upload_url")) else {
            return Err(Trouble::new(Why::Refused, "no address for the video"));
        };
        self.tools.secrets.add(&place);
        kept(keep, &id)?;
        Ok((id, place))
    }
}

impl Publish for Tiktok<'_> {
    /// The status may be asked for 30 times a minute.
    const PACE: (Duration, usize) = (Duration::from_secs(5), 60);

    fn tools(&self) -> Tools<'_> {
        self.tools
    }

    fn written(&self) -> SystemTime {
        *self.written.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every use gives a new login and ends the old one, so the new one is written down first. The
    /// answer has the permissions too, `scope`, "a comma-separated list of the scopes the user
    /// authorized": <https://developers.tiktok.com/docs/en/oauth-refresh-a-user-access-token>
    async fn token(&self) -> Result<String, Trouble> {
        let at = format!("{}/v2/oauth/token/", self.tools.settings.tiktok);
        let request = self.tools.http.post(at).form(&[
            ("client_key", &*self.account.client_key),
            ("client_secret", &self.account.client_secret),
            ("grant_type", "refresh_token"),
            ("refresh_token", &self.account.refresh_token),
        ]);
        let answer = send(request, SHORT).await?;
        if answer.is_broken() {
            return Err(answer.trouble());
        }
        let told = answer.json();
        let (Some(access), Some(refresh)) =
            (told["access_token"].as_str(), told["refresh_token"].as_str())
        else {
            return Err(Trouble::new(Why::Login, answer.told()));
        };
        self.tools.secrets.add(access);
        self.tools.secrets.add(refresh);
        let new = accounts::Tiktok {
            client_key: self.account.client_key.clone(),
            client_secret: self.account.client_secret.clone(),
            refresh_token: refresh.into(),
        };
        let written = self.written();
        match self.accounts.renew(Service::Tiktok, written, &new) {
            Ok(now) => *self.written.lock().unwrap_or_else(PoisonError::into_inner) = now,
            Err(error) => {
                tracing::error!(%error, "the new login of TikTok is not kept");
                let answer = format!("the new login was not kept: {error}");
                return Err(Trouble::new(Why::Login, answer));
            }
        }
        permissions::TIKTOK.check(&listed(told["scope"].as_str().unwrap_or_default()))?;
        Ok(access.into())
    }

    /// The last piece of the last chunk gives TikTok the whole video.
    async fn publish(
        &self,
        before: Before,
        token: &str,
        video: &Video,
        _: &Text,
        keep: Keep<'_>,
    ) -> Result<Done, Failure> {
        let size = video.size();
        let (id, place) = match self.begin(token, size, keep).await {
            Ok(begun) => begun,
            Err(trouble) => return Err(before.failure(trouble)),
        };
        // As long as there are chunks to come, the proof stays here.
        let mut before = Some(before);
        let (chunk, count) = chunks(size);
        for number in 0..count {
            let from = number * chunk;
            let is_last = number + 1 == count;
            let length = if is_last { size - from } else { chunk };
            let request = self
                .tools
                .http
                .put(&place)
                .header(CONTENT_TYPE, "video/mp4")
                .header(CONTENT_RANGE, format!("bytes {from}-{}/{size}", from + length - 1));
            let gate = Gate::new(if is_last { before.take() } else { None });
            let sent = send(video.put_into(request, from, length, &gate), LONG).await;
            if is_last {
                before = gate.take_back();
            }
            let trouble = match (untouched(video), sent) {
                (_, Ok(answer)) if answer.is_good() => continue,
                (Err(changed), _) => changed,
                (_, Ok(answer)) => answer.trouble(),
                (_, Err(trouble)) => trouble,
            };
            return match before {
                Some(before) => Err(before.failure(trouble)),
                // Every byte has left, so the status has to tell.
                None => self.look(token, &id, trouble.answer).await,
            };
        }
        self.look(token, &id, String::new()).await
    }

    async fn look_once(&self, token: &str, id: &str) -> Look {
        let about = json!({ "publish_id": id });
        let status = match self.ask(token, "/v2/post/publish/status/fetch/", &about).await {
            Ok(status) => status,
            Err(trouble) => return trouble.into(),
        };
        let done = |note| Look::Out(Done { link: None, note, answer: status.told() });
        match status.json()["data"]["status"].as_str() {
            Some("SEND_TO_USER_INBOX") => done(Some(Note::InInbox)),
            Some("PUBLISH_COMPLETE") => done(None),
            _ => NotOut::tiktok(&status).map_or_else(|| Look::Open(status.told()), Look::Not),
        }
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
