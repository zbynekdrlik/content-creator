//! <https://developers.facebook.com/docs/instagram-platform/content-publishing/>, read on
//! 30.12.2026. Nobody sees anything before the call of `media_publish`.
//!
//! Instagram fetches the video itself. When the bytes are sent to `rupload.facebook.com`, it works
//! on them before it answers, and gives up over a clip as long as ours.

use std::time::{Duration, SystemTime};

use cc_core::Text;

use crate::http::{Answer, SHORT, send, send_out};
use crate::meta::{Graph, is_not_ready};
use crate::proof::{Before, Failure, NotOut, Trouble, Why};
use crate::share::share;
use crate::{Done, Keep, Look, Note, Publish, Tools, Video, kept, permissions};

/// How often it is published when Instagram says that the video is not ready after all. It is the
/// same container each time, and one container is one post.
const TRIES: usize = 3;

pub struct Instagram<'a>(pub Graph<'a>);

/// Whether the container can be published.
enum Ready {
    Yes,
    /// The status has said more than was asked for.
    Said(Result<Done, NotOut>),
    /// Not yet, after all the patience.
    No(Trouble),
}

impl Instagram<'_> {
    async fn state(&self, token: &str, container: &str) -> Result<Answer, Trouble> {
        let at = format!("{}/{container}", self.tools().settings.graph);
        let request = self.tools().http.get(at).query(&[("fields", "status_code,status")]);
        self.0.ask(token, request).await
    }

    async fn link(&self, token: &str, media: &str) -> Option<String> {
        let at = format!("{}/{media}", self.tools().settings.graph);
        // https://developers.facebook.com/docs/instagram-platform/reference/instagram-media
        let request = self.tools().http.get(at).query(&[("fields", "permalink")]);
        let told = self.0.ask(token, request).await.ok()?.json();
        told["permalink"].as_str().map(Into::into)
    }

    /// Until Instagram has worked on the video. One question without an answer is no reason to
    /// begin the whole upload anew.
    async fn ready(&self, token: &str, container: &str) -> Ready {
        let mut last = Trouble::new(Why::Unreachable, "");
        for _ in 0..Self::PACE.1 {
            last = match self.state(token, container).await {
                Ok(status) if status.json()["status_code"] == "FINISHED" => return Ready::Yes,
                Ok(status) => match read(&status) {
                    Look::Out(done) => return Ready::Said(Ok(done)),
                    Look::Not(not_out) => return Ready::Said(Err(not_out)),
                    Look::Open(told) | Look::Working(told) | Look::Silent(told) => {
                        Trouble::new(Why::Unreachable, told)
                    }
                },
                Err(trouble) if trouble.why == Why::Unreachable => trouble,
                Err(trouble) => return Ready::No(trouble),
            };
            tokio::time::sleep(self.tools().settings.wait(Self::PACE.0)).await;
        }
        Ready::No(last)
    }

    async fn prepare(
        &self,
        token: &str,
        video: &Video,
        text: &Text,
        keep: Keep<'_>,
    ) -> Result<String, Trouble> {
        let Tools { http, settings, .. } = self.tools();
        let at = format!("{}/{}/media", settings.graph, self.0.account.account_id);
        let shared = share(self.tools(), video).await?;
        let begin = http.post(at).form(&[
            ("media_type", "REELS"),
            ("video_url", &shared.address),
            ("caption", &text.text),
        ]);
        let begun = self.0.ask(token, begin).await?;
        let Some(container) = begun.json()["id"].as_str().map(ToOwned::to_owned) else {
            return Err(Trouble::new(Why::Refused, begun.told()));
        };
        kept(keep, &container)?;
        Ok(container)
    }
}

fn read(status: &Answer) -> Look {
    if status.json()["status_code"] == "PUBLISHED" {
        return Look::Out(Done { link: None, note: None, answer: status.told() });
    }
    NotOut::instagram(status).map_or_else(|| Look::Open(status.told()), Look::Not)
}

impl Publish for Instagram<'_> {
    /// "We recommend querying a container's status once per minute, for no more than 5 minutes."
    const PACE: (Duration, usize) = (Duration::from_secs(60), 6);

    fn tools(&self) -> Tools<'_> {
        self.0.tools
    }

    fn written(&self) -> SystemTime {
        self.0.written
    }

    async fn token(&self) -> Result<String, Trouble> {
        self.0.token(&permissions::INSTAGRAM).await
    }

    async fn publish(
        &self,
        before: Before,
        token: &str,
        video: &Video,
        text: &Text,
        keep: Keep<'_>,
    ) -> Result<Done, Failure> {
        let container = match self.prepare(token, video, text, keep).await {
            Ok(container) => container,
            Err(trouble) => return Err(before.failure(trouble)),
        };
        let Tools { http, settings, .. } = self.tools();
        let at = format!("{}/{}/media_publish", settings.graph, self.0.account.account_id);

        let mut before = Some(before);
        let mut refusal = String::new();
        for _ in 0..TRIES {
            match self.ready(token, &container).await {
                Ready::Yes => {}
                Ready::Said(said) => return Ok(said?),
                Ready::No(trouble) => {
                    return Err(match &before {
                        Some(before) => before.failure(trouble),
                        None => trouble.into(),
                    });
                }
            }
            let request =
                http.post(&at).bearer_auth(token).form(&[("creation_id", container.as_str())]);
            let answer = match before.take() {
                Some(before) => send_out(before, request).await,
                None => send(request, SHORT).await.map_err(|trouble| (None, trouble)),
            };
            refusal = match answer {
                Ok(answer) if answer.is_good() => {
                    let told = answer.json();
                    let Some(media) = told["id"].as_str() else {
                        return self.look(token, &container, answer.told()).await;
                    };
                    // https://developers.facebook.com/docs/instagram-platform/instagram-graph-api/reference/ig-user/media_publish
                    let is_bare = told["config_issue"] == "CAPTION_NOT_ATTACHED";
                    let note = is_bare.then_some(Note::NoCaption);
                    let link = self.link(token, media).await;
                    return Ok(Done { link, note, answer: answer.told() });
                }
                Err((Some(before), trouble)) => return Err(before.failure(trouble)),
                Err((None, trouble)) => {
                    return self.look(token, &container, trouble.answer).await;
                }
                Ok(answer) if is_not_ready(&answer) => answer.told(),
                // Whatever it says, only the container knows.
                Ok(answer) => return self.look(token, &container, answer.told()).await,
            };
            tokio::time::sleep(settings.wait(Duration::from_secs(10))).await;
        }
        self.look(token, &container, refusal).await
    }

    async fn look_once(&self, token: &str, container: &str) -> Look {
        match self.state(token, container).await {
            Ok(status) => read(&status),
            Err(trouble) => trouble.into(),
        }
    }
}
