//! A reel on a Facebook page:
//! <https://developers.facebook.com/docs/video-api/guides/reels-publishing/>, read on 28.12.2026.
//! Nobody sees anything before the phase `finish`.

use std::path::Path;
use std::time::Duration;

use cc_core::Text;
use serde_json::json;

use crate::accounts::Meta;
use crate::http::{LONG, SHORT, Silence, send, size, with_part};
use crate::meta::{Graph, failure, is_surely_refused};
use crate::{Done, Failure, Look, Publish, Settings, Why};

/// The guide names no pace for asking. Ten minutes in all.
const EVERY: Duration = Duration::from_secs(10);
const TIMES: usize = 60;

pub struct Facebook<'a> {
    pub http: &'a reqwest::Client,
    pub settings: &'a Settings,
    /// The number of the page and its own token.
    pub account: Meta,
}

impl Facebook<'_> {
    fn graph(&self) -> Graph<'_> {
        Graph { token: &self.account.access_token }
    }

    async fn look_once(&self, video: &str) -> Look {
        let at = format!("{}/{video}", self.settings.graph);
        let told = match self.graph().ask(self.http.get(at).query(&[("fields", "status")])).await {
            Ok(told) => told,
            Err(failure) => return Look::Open(failure.answer),
        };
        let status = &told["status"];
        let publishing = &status["publishing_phase"];
        if publishing["publish_status"] == "published" {
            // The guide names no address of the reel; the page has that of the account.
            return Look::Out(Done { link: None, note: None, answer: told.to_string() });
        }
        let is_over =
            matches!(status["video_status"].as_str(), Some("error" | "expired" | "upload_failed"));
        if is_over
            || status["processing_phase"]["status"] == "error"
            || publishing["status"] == "error"
            || publishing["publish_status"] == "error"
        {
            return Look::Not(Failure::certain(Why::Refused, told.to_string()));
        }
        Look::Open(told.to_string())
    }

    /// Whether the reel is out. "success" at the end of the upload says only that Facebook begins
    /// to work on it, so this is asked after a good answer too.
    async fn look(&self, video: &str, begun: String) -> Result<Done, Failure> {
        let mut last = begun;
        for _ in 0..TIMES {
            match self.look_once(video).await {
                Look::Out(done) => return Ok(done),
                Look::Not(failure) => return Err(failure),
                Look::Open(told) => last = told,
            }
            tokio::time::sleep(self.settings.wait(EVERY)).await;
        }
        Err(Failure::unknown(last))
    }
}

impl Publish for Facebook<'_> {
    async fn publish(&self, video: &Path, text: &Text) -> Result<Done, Failure> {
        let size = size(video).await?;
        let reels = format!("{}/{}/video_reels", self.settings.graph, self.account.account_id);

        let begin = self.http.post(&reels).json(&json!({ "upload_phase": "start" }));
        let begun = self.graph().ask(begin).await?;
        let Some(id) = begun["video_id"].as_str() else {
            return Err(Failure::certain(Why::Refused, begun.to_string()));
        };

        let upload = self
            .http
            .post(format!("{}/{id}", self.settings.facebook_upload))
            .header("Authorization", format!("OAuth {}", self.account.access_token))
            .header("Content-Type", "application/octet-stream")
            .header("offset", 0)
            .header("file_size", size);
        let upload = with_part(upload, video, 0, size).await?;
        let answer = send(upload, LONG).await.map_err(Silence::failure)?;
        if !answer.is_good() || answer.json()["success"] != true {
            return Err(failure(&answer));
        }

        let finish = self.http.post(&reels).bearer_auth(&self.account.access_token).form(&[
            ("upload_phase", "finish"),
            ("video_id", id),
            ("video_state", "PUBLISHED"),
            ("description", &text.text),
        ]);
        match send(finish, SHORT).await {
            Err(silence) if silence.is_unsent => Err(silence.failure()),
            Err(silence) => self.look(id, silence.what).await,
            Ok(answer) if answer.is_good() => self.look(id, answer.told()).await,
            // Whatever it says, the video knows better.
            Ok(answer) => match self.look_once(id).await {
                Look::Out(done) => Ok(done),
                Look::Not(failure) => Err(failure),
                Look::Open(_) if is_surely_refused(&answer) => Err(failure(&answer)),
                Look::Open(_) => self.look(id, answer.told()).await,
            },
        }
    }
}
