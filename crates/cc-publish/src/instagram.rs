//! <https://developers.facebook.com/docs/instagram-platform/content-publishing/> and
//! <https://developers.facebook.com/docs/instagram-platform/content-publishing/resumable-uploads/>,
//! read on 28.12.2026. Nobody sees anything before the call of `media_publish`.

use std::path::Path;
use std::time::Duration;

use cc_core::Text;

use crate::accounts::Meta;
use crate::http::{LONG, SHORT, Silence, send, size, with_part};
use crate::meta::{Graph, failure, is_surely_refused};
use crate::{Done, Failure, Look, Note, Publish, Settings, Why};

/// "We recommend querying a container's status once per minute, for no more than 5 minutes."
const EVERY: Duration = Duration::from_secs(60);
const TIMES: usize = 6;

pub struct Instagram<'a> {
    pub http: &'a reqwest::Client,
    pub settings: &'a Settings,
    pub account: Meta,
}

impl Instagram<'_> {
    fn graph(&self) -> Graph<'_> {
        Graph { token: &self.account.access_token }
    }

    /// `EXPIRED`, `ERROR`, `FINISHED`, `IN_PROGRESS` or `PUBLISHED`, with the words to it.
    async fn state(&self, container: &str) -> Result<(String, String), Failure> {
        let at = format!("{}/{container}", self.settings.graph);
        let told =
            self.graph().ask(self.http.get(at).query(&[("fields", "status_code,status")])).await?;
        let code = told["status_code"].as_str().unwrap_or_default().to_owned();
        Ok((code, told.to_string()))
    }

    async fn link(&self, media: &str) -> Option<String> {
        let at = format!("{}/{media}", self.settings.graph);
        // https://developers.facebook.com/docs/instagram-platform/reference/instagram-media
        let told = self.graph().ask(self.http.get(at).query(&[("fields", "permalink")])).await;
        told.ok()?["permalink"].as_str().map(Into::into)
    }

    async fn look_once(&self, container: &str) -> Look {
        match self.state(container).await {
            Ok((code, told)) => match &*code {
                "PUBLISHED" => Look::Out(Done { link: None, note: None, answer: told }),
                "ERROR" | "EXPIRED" => Look::Not(Failure::certain(Why::Refused, told)),
                _ => Look::Open(told),
            },
            Err(failure) => Look::Open(failure.answer),
        }
    }

    /// Nobody told whether it is out, so the container is asked.
    async fn look(&self, container: &str, lost: String) -> Result<Done, Failure> {
        let mut last = lost;
        for _ in 0..TIMES {
            match self.look_once(container).await {
                Look::Out(done) => return Ok(done),
                Look::Not(failure) => return Err(failure),
                Look::Open(told) => last = told,
            }
            tokio::time::sleep(self.settings.wait(EVERY)).await;
        }
        Err(Failure::unknown(last))
    }
}

impl Publish for Instagram<'_> {
    async fn publish(&self, video: &Path, text: &Text) -> Result<Done, Failure> {
        let size = size(video).await?;
        let account = format!("{}/{}", self.settings.graph, self.account.account_id);

        let begin = self.http.post(format!("{account}/media")).form(&[
            ("media_type", "REELS"),
            ("upload_type", "resumable"),
            ("caption", &text.text),
        ]);
        let container = self.graph().ask(begin).await?;
        let Some(container) = container["id"].as_str() else {
            return Err(Failure::certain(Why::Refused, container.to_string()));
        };

        let upload = self
            .http
            .post(format!("{}/{container}", self.settings.instagram_upload))
            .header("Authorization", format!("OAuth {}", self.account.access_token))
            .header("offset", 0)
            .header("file_size", size);
        let upload = with_part(upload, video, 0, size).await?;
        let answer = send(upload, LONG).await.map_err(Silence::failure)?;
        if !answer.is_good() || answer.json()["success"] != true {
            return Err(failure(&answer));
        }

        let mut is_ready = false;
        let mut last = String::new();
        for _ in 0..TIMES {
            let (code, told) = self.state(container).await?;
            match &*code {
                "FINISHED" => {
                    is_ready = true;
                    break;
                }
                "ERROR" | "EXPIRED" => return Err(Failure::certain(Why::Refused, told)),
                _ => last = told,
            }
            tokio::time::sleep(self.settings.wait(EVERY)).await;
        }
        if !is_ready {
            return Err(Failure::certain(Why::Unreachable, last));
        }

        let publish = self
            .http
            .post(format!("{account}/media_publish"))
            .bearer_auth(&self.account.access_token)
            .form(&[("creation_id", container)]);
        let answer = match send(publish, SHORT).await {
            Ok(answer) => answer,
            Err(silence) if silence.is_unsent => return Err(silence.failure()),
            Err(silence) => return self.look(container, silence.what).await,
        };
        if !answer.is_good() {
            // Whatever it says, the container knows better.
            return match self.look_once(container).await {
                Look::Out(done) => Ok(done),
                Look::Not(failure) => Err(failure),
                Look::Open(_) if is_surely_refused(&answer) => Err(failure(&answer)),
                Look::Open(_) => self.look(container, answer.told()).await,
            };
        }
        let told = answer.json();
        let Some(media) = told["id"].as_str() else {
            return self.look(container, answer.told()).await;
        };
        // https://developers.facebook.com/docs/instagram-platform/instagram-graph-api/reference/ig-user/media_publish
        let note = (told["config_issue"] == "CAPTION_NOT_ATTACHED").then_some(Note::NoCaption);
        Ok(Done { link: self.link(media).await, note, answer: answer.told() })
    }
}
