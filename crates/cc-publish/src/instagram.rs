//! <https://developers.facebook.com/docs/instagram-platform/content-publishing/> and
//! <https://developers.facebook.com/docs/instagram-platform/content-publishing/resumable-uploads/>,
//! read on 28.12.2026. Nobody sees anything before the call of `media_publish`.

use std::time::Duration;

use cc_core::Text;

use crate::http::{Answer, LONG, SHORT, Silence, send, with_part};
use crate::meta::{Graph, failure, is_not_ready, is_surely_refused};
use crate::{
    Done, Failure, Keep, Look, Note, Publish, Tools, Video, Why, kept, permissions, untouched,
};

/// How often it is published when Instagram says that the video is not ready after all.
const TRIES: usize = 3;

pub struct Instagram<'a>(pub Graph<'a>);

impl Instagram<'_> {
    /// `EXPIRED`, `ERROR`, `FINISHED`, `IN_PROGRESS` or `PUBLISHED`, with the words to it.
    async fn state(&self, token: &str, container: &str) -> Result<(String, String), Failure> {
        let at = format!("{}/{container}", self.tools().settings.graph);
        let request = self.tools().http.get(at).query(&[("fields", "status_code,status")]);
        let told = self.0.ask(token, request).await?;
        let code = told["status_code"].as_str().unwrap_or_default().to_owned();
        Ok((code, told.to_string()))
    }

    async fn link(&self, token: &str, media: &str) -> Option<String> {
        let at = format!("{}/{media}", self.tools().settings.graph);
        // https://developers.facebook.com/docs/instagram-platform/reference/instagram-media
        let request = self.tools().http.get(at).query(&[("fields", "permalink")]);
        self.0.ask(token, request).await.ok()?["permalink"].as_str().map(Into::into)
    }

    /// Until Instagram has worked on the video. One question without an answer is no reason to
    /// begin the whole upload anew.
    async fn ready(&self, token: &str, container: &str) -> Result<(), Failure> {
        let mut last = Failure::certain(Why::Unreachable, "");
        for _ in 0..Self::PACE.1 {
            match self.state(token, container).await {
                Ok((code, told)) => match &*code {
                    "FINISHED" => return Ok(()),
                    "ERROR" | "EXPIRED" => return Err(Failure::certain(Why::Refused, told)),
                    _ => last = Failure::certain(Why::Unreachable, told),
                },
                Err(failure) if failure.why == Why::Unreachable => last = failure,
                Err(failure) => return Err(failure),
            }
            tokio::time::sleep(self.tools().settings.wait(Self::PACE.0)).await;
        }
        Err(last)
    }

    async fn out(&self, token: &str, container: &str, answer: Answer) -> Result<Done, Failure> {
        let told = answer.json();
        let Some(media) = told["id"].as_str() else {
            return self.look(token, container, answer.told()).await;
        };
        // https://developers.facebook.com/docs/instagram-platform/instagram-graph-api/reference/ig-user/media_publish
        let note = (told["config_issue"] == "CAPTION_NOT_ATTACHED").then_some(Note::NoCaption);
        Ok(Done { link: self.link(token, media).await, note, answer: answer.told() })
    }
}

impl Publish for Instagram<'_> {
    /// "We recommend querying a container's status once per minute, for no more than 5 minutes."
    const PACE: (Duration, usize) = (Duration::from_secs(60), 6);

    fn tools(&self) -> Tools<'_> {
        self.0.tools
    }

    async fn token(&self) -> Result<String, Failure> {
        self.0.token(&permissions::INSTAGRAM).await
    }

    async fn publish(
        &self,
        token: &str,
        video: &Video,
        text: &Text,
        keep: Keep<'_>,
    ) -> Result<Done, Failure> {
        let Tools { http, settings, .. } = self.tools();
        let account = format!("{}/{}", settings.graph, self.0.account.account_id);

        let begin = http.post(format!("{account}/media")).form(&[
            ("media_type", "REELS"),
            ("upload_type", "resumable"),
            ("caption", &text.text),
        ]);
        let begun = self.0.ask(token, begin).await?;
        let Some(container) = begun["id"].as_str() else {
            return Err(Failure::certain(Why::Refused, begun.to_string()));
        };
        kept(keep, container)?;

        let upload = http
            .post(format!("{}/{container}", settings.instagram_upload))
            .header("Authorization", format!("OAuth {token}"))
            .header("offset", 0)
            .header("file_size", video.size());
        let upload = with_part(upload, video, 0, video.size());
        let answer = send(upload, LONG).await.map_err(Silence::failure)?;
        if !answer.is_good() || answer.json()["success"] != true {
            return Err(failure(&answer));
        }
        untouched(video)?;

        let mut last = Failure::certain(Why::Refused, "");
        for _ in 0..TRIES {
            self.ready(token, container).await?;
            let publish = http
                .post(format!("{account}/media_publish"))
                .bearer_auth(token)
                .form(&[("creation_id", container)]);
            let answer = match send(publish, SHORT).await {
                Ok(answer) if answer.is_good() => return self.out(token, container, answer).await,
                Ok(answer) => answer,
                Err(silence) if silence.is_unsent => return Err(silence.failure()),
                Err(silence) => return self.look(token, container, silence.what).await,
            };
            // Whatever it says, the container knows better.
            match self.look_once(token, container).await {
                Look::Out(done) => return Ok(done),
                Look::Not(failure) => return Err(failure),
                // Nothing is out, and the container is still good.
                Look::Open(_) if is_not_ready(&answer) => last = failure(&answer),
                Look::Open(_) if is_surely_refused(&answer) => return Err(failure(&answer)),
                Look::Open(_) => return self.look(token, container, answer.told()).await,
            }
            tokio::time::sleep(settings.wait(Duration::from_secs(10))).await;
        }
        Err(last)
    }

    async fn look_once(&self, token: &str, container: &str) -> Look {
        match self.state(token, container).await {
            Ok((code, told)) => match &*code {
                "PUBLISHED" => Look::Out(Done { link: None, note: None, answer: told }),
                "ERROR" | "EXPIRED" => Look::Not(Failure::certain(Why::Refused, told)),
                _ => Look::Open(told),
            },
            Err(failure) => Look::Open(failure.answer),
        }
    }
}
