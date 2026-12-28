//! <https://developers.facebook.com/docs/instagram-platform/content-publishing/> and
//! <https://developers.facebook.com/docs/instagram-platform/content-publishing/resumable-uploads/>,
//! read on 28.12.2026. Nobody sees anything before the call of `media_publish`.

use std::path::Path;
use std::time::Duration;

use cc_core::Text;
use serde_json::Value;

use crate::accounts::Meta;
use crate::http::{Answer, LONG, SHORT, Silence, send, size, with_part};
use crate::{Done, Failure, Note, Publish, Settings, Why};

/// "We recommend querying a container's status once per minute, for no more than 5 minutes."
const EVERY: Duration = Duration::from_secs(60);
const TIMES: usize = 6;

pub struct Instagram<'a> {
    pub http: &'a reqwest::Client,
    pub settings: &'a Settings,
    pub account: Meta,
}

/// The codes are on
/// <https://developers.facebook.com/docs/instagram-platform/instagram-graph-api/reference/error-codes>
/// and <https://developers.facebook.com/docs/graph-api/guides/error-handling>.
fn failure(answer: &Answer) -> Failure {
    let mut failure = answer.failure();
    if answer.json()["error"]["code"] == 190 {
        failure.why = Why::Login;
    }
    failure
}

/// A fault on their side comes with 400 too: `is_transient`, or -1, "Instagram server error".
fn is_their_fault(answer: &Answer) -> bool {
    let error = &answer.json()["error"];
    answer.is_broken() || error["is_transient"] == true || error["code"] == -1
}

impl Instagram<'_> {
    async fn ask(&self, request: reqwest::RequestBuilder) -> Result<Value, Failure> {
        let request = request.bearer_auth(&self.account.access_token);
        let answer = send(request, SHORT).await.map_err(Silence::failure)?;
        if answer.is_good() { Ok(answer.json()) } else { Err(failure(&answer)) }
    }

    /// `EXPIRED`, `ERROR`, `FINISHED`, `IN_PROGRESS` or `PUBLISHED`, with the words to it.
    async fn state(&self, container: &str) -> Result<(String, String), Failure> {
        let at = format!("{}/{container}", self.settings.instagram);
        let told = self.ask(self.http.get(at).query(&[("fields", "status_code,status")])).await?;
        let code = told["status_code"].as_str().unwrap_or_default().to_owned();
        Ok((code, told.to_string()))
    }

    async fn link(&self, media: &str) -> Option<String> {
        let at = format!("{}/{media}", self.settings.instagram);
        // https://developers.facebook.com/docs/instagram-platform/reference/instagram-media
        let told = self.ask(self.http.get(at).query(&[("fields", "permalink")])).await;
        told.ok()?["permalink"].as_str().map(Into::into)
    }

    /// Nobody told whether it is out, so the container is asked.
    async fn look(&self, container: &str, lost: String) -> Result<Done, Failure> {
        let mut last = lost;
        for _ in 0..TIMES {
            match self.state(container).await {
                Ok((code, told)) => match &*code {
                    "PUBLISHED" => return Ok(Done { link: None, note: None, answer: told }),
                    "ERROR" | "EXPIRED" => return Err(Failure::certain(Why::Refused, told)),
                    _ => last = told,
                },
                Err(failure) => last = failure.answer,
            }
            tokio::time::sleep(self.settings.wait(EVERY)).await;
        }
        Err(Failure::unknown(last))
    }
}

impl Publish for Instagram<'_> {
    async fn publish(&self, video: &Path, text: &Text) -> Result<Done, Failure> {
        let size = size(video).await?;
        let account = format!("{}/{}", self.settings.instagram, self.account.account_id);

        let begin = self.http.post(format!("{account}/media")).form(&[
            ("media_type", "REELS"),
            ("upload_type", "resumable"),
            ("caption", &text.text),
        ]);
        let container = self.ask(begin).await?;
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
            if is_their_fault(&answer) {
                return self.look(container, answer.told()).await;
            }
            return Err(failure(&answer));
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
