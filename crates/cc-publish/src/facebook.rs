//! A reel on a Facebook page:
//! <https://developers.facebook.com/docs/video-api/guides/reels-publishing/>, read on 28.12.2026.
//! Nobody sees anything before the phase `finish`.

use std::time::Duration;

use cc_core::Text;
use serde_json::json;

use crate::http::{LONG, SHORT, Silence, send, with_part};
use crate::meta::{Graph, failure, is_surely_refused};
use crate::{Done, Failure, Keep, Look, Publish, Tools, Video, Why, kept, permissions, untouched};

/// "Duration: 3 to 90 seconds."
const LONGEST: f64 = 90.0;

pub struct Facebook<'a>(pub Graph<'a>);

impl Publish for Facebook<'_> {
    /// The guide names no pace for asking. Ten minutes in all.
    const PACE: (Duration, usize) = (Duration::from_secs(10), 60);

    fn tools(&self) -> Tools<'_> {
        self.0.tools
    }

    async fn token(&self) -> Result<String, Failure> {
        self.0.token(&permissions::FACEBOOK).await
    }

    async fn publish(
        &self,
        token: &str,
        video: &Video,
        text: &Text,
        keep: Keep<'_>,
    ) -> Result<Done, Failure> {
        let seconds = video.seconds().map_err(|e| Failure::certain(Why::File, e.to_string()))?;
        if seconds > LONGEST {
            return Err(Failure::certain(Why::TooLong, format!("{seconds:.1} s")));
        }
        let Tools { http, settings, .. } = self.tools();
        let reels = format!("{}/{}/video_reels", settings.graph, self.0.account.account_id);

        let begin = http.post(&reels).json(&json!({ "upload_phase": "start" }));
        let begun = self.0.ask(token, begin).await?;
        let Some(id) = begun["video_id"].as_str() else {
            return Err(Failure::certain(Why::Refused, begun.to_string()));
        };
        kept(keep, id)?;

        let upload = http
            .post(format!("{}/{id}", settings.facebook_upload))
            .header("Authorization", format!("OAuth {token}"))
            .header("Content-Type", "application/octet-stream")
            .header("offset", 0)
            .header("file_size", video.size());
        let upload = with_part(upload, video, 0, video.size());
        let answer = send(upload, LONG).await.map_err(Silence::failure)?;
        if !answer.is_good() || answer.json()["success"] != true {
            return Err(failure(&answer));
        }
        untouched(video)?;

        let finish = http.post(&reels).bearer_auth(token).form(&[
            ("upload_phase", "finish"),
            ("video_id", id),
            ("video_state", "PUBLISHED"),
            ("description", &text.text),
        ]);
        match send(finish, SHORT).await {
            Err(silence) if silence.is_unsent => Err(silence.failure()),
            Err(silence) => self.look(token, id, silence.what).await,
            // "success" says only that Facebook begins to work on it.
            Ok(answer) if answer.is_good() => self.look(token, id, answer.told()).await,
            // Whatever it says, the video knows better.
            Ok(answer) => match self.look_once(token, id).await {
                Look::Out(done) => Ok(done),
                Look::Not(failure) => Err(failure),
                Look::Open(_) if is_surely_refused(&answer) => Err(failure(&answer)),
                Look::Open(_) => self.look(token, id, answer.told()).await,
            },
        }
    }

    async fn look_once(&self, token: &str, video: &str) -> Look {
        let at = format!("{}/{video}", self.tools().settings.graph);
        let request = self.tools().http.get(at).query(&[("fields", "status")]);
        let told = match self.0.ask(token, request).await {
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
}
