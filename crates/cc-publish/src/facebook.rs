//! A reel on a Facebook page:
//! <https://developers.facebook.com/docs/video-api/guides/reels-publishing/>, read on 28.12.2026.
//! Nobody sees anything before the phase `finish`.

use std::time::{Duration, SystemTime};

use cc_core::Text;
use serde_json::json;

use crate::http::send_out;
use crate::meta::Graph;
use crate::proof::{Before, Failure, NotOut, Trouble, Why};
use crate::{Done, Keep, Look, Publish, Tools, Video, kept, permissions};

/// "Duration: 3 to 90 seconds."
const LONGEST: f64 = 90.0;

pub struct Facebook<'a>(pub Graph<'a>);

impl Facebook<'_> {
    fn reels(&self) -> String {
        format!("{}/{}/video_reels", self.tools().settings.graph, self.0.account.account_id)
    }

    async fn prepare(&self, token: &str, video: &Video, keep: Keep<'_>) -> Result<String, Trouble> {
        let seconds = video.seconds().map_err(|e| Trouble::new(Why::File, e.to_string()))?;
        if seconds > LONGEST {
            return Err(Trouble::new(Why::TooLong, format!("{seconds:.1} s")));
        }
        let Tools { http, settings, .. } = self.tools();
        let begin = http.post(self.reels()).json(&json!({ "upload_phase": "start" }));
        let begun = self.0.ask(token, begin).await?;
        let Some(id) = begun.json()["video_id"].as_str().map(ToOwned::to_owned) else {
            return Err(Trouble::new(Why::Refused, begun.told()));
        };
        kept(keep, &id)?;
        self.0.upload(token, format!("{}/{id}", settings.facebook_upload), video).await?;
        Ok(id)
    }
}

impl Publish for Facebook<'_> {
    /// The guide names no pace for asking. Ten minutes in all.
    const PACE: (Duration, usize) = (Duration::from_secs(10), 60);

    fn tools(&self) -> Tools<'_> {
        self.0.tools
    }

    fn written(&self) -> SystemTime {
        self.0.written
    }

    async fn token(&self) -> Result<String, Trouble> {
        self.0.token(&permissions::FACEBOOK).await
    }

    async fn publish(
        &self,
        before: Before,
        token: &str,
        video: &Video,
        text: &Text,
        keep: Keep<'_>,
    ) -> Result<Done, Failure> {
        let id = match self.prepare(token, video, keep).await {
            Ok(id) => id,
            Err(trouble) => return Err(before.failure(trouble)),
        };
        let finish = self.tools().http.post(self.reels()).bearer_auth(token).form(&[
            ("upload_phase", "finish"),
            ("video_id", &*id),
            ("video_state", "PUBLISHED"),
            ("description", &text.text),
        ]);
        let said = match send_out(before, finish).await {
            Err((Some(before), trouble)) => return Err(before.failure(trouble)),
            Err((None, trouble)) => trouble.answer,
            // "success" says only that Facebook begins to work on it, and after a refusal too only
            // the video knows.
            Ok(answer) => answer.told(),
        };
        self.look(token, &id, said).await
    }

    async fn look_once(&self, token: &str, video: &str) -> Look {
        let at = format!("{}/{video}", self.tools().settings.graph);
        let request = self.tools().http.get(at).query(&[("fields", "status")]);
        let status = match self.0.ask(token, request).await {
            Ok(status) => status,
            Err(trouble) => return trouble.into(),
        };
        if status.json()["status"]["publishing_phase"]["publish_status"] == "published" {
            // The guide names no address; this is that of the first real one, of 30.12.2026.
            let link = Some(format!("https://www.facebook.com/reel/{video}/"));
            return Look::Out(Done { link, note: None, answer: status.told() });
        }
        NotOut::facebook(&status).map_or_else(|| Look::Open(status.told()), Look::Not)
    }
}
