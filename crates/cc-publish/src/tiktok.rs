//! TikTok, through Zernio. TikTok approves no program that is only for one's own accounts, and
//! Zernio is approved. Read on 30.12.2026:
//! - <https://docs.zernio.com/platforms/tiktok/posts>
//! - <https://docs.zernio.com/v2/posts/create-post> and <https://docs.zernio.com/v2/posts/update-post>
//! - <https://docs.zernio.com/guides/post-lifecycle>
//!
//! A post is first a draft at Zernio, which TikTok knows nothing about, and its number is written
//! down. Nobody sees anything before the call that says `publishNow`.

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use cc_core::Text;
use reqwest::RequestBuilder;
use serde_json::{Value, json};

use crate::accounts::Zernio;
use crate::http::{Answer, SHORT, send, send_out};
use crate::proof::{Before, Failure, NotOut, Trouble, Why};
use crate::share::share;
use crate::{Done, Keep, Look, Note, OnAccount, Publish, Tools, Video, kept, permissions};

/// How often it is asked for the address of a video that is out. "TikTok exposes the video id some
/// minutes after publishing."
const LOOKS_FOR_LINK: usize = 12;

/// So many videos of the account are asked for: the most that Zernio gives at once.
const VIDEOS: &str = "100";

pub struct Tiktok<'a> {
    tools: Tools<'a>,
    account: Zernio,
    written: SystemTime,
}

/// What stands after it says only who has asked.
fn bare(address: &str) -> &str {
    address.split('?').next().unwrap_or(address)
}

fn trouble(answer: &Answer) -> Trouble {
    let mut trouble = answer.trouble();
    let code = &answer.json()["error"]["code"];
    if ["reconnect_required", "account_disconnected"].iter().any(|over| code == over) {
        trouble.why = Why::Login;
    }
    trouble
}

impl<'a> Tiktok<'a> {
    pub fn new(tools: Tools<'a>, account: Zernio, written: SystemTime) -> Self {
        tools.secrets.add(&account.api_key);
        Self { tools, account, written }
    }

    fn at(&self, path: &str) -> String {
        format!("{}/{path}", self.tools.settings.zernio)
    }

    /// Only a good answer.
    async fn ask(&self, key: &str, request: RequestBuilder) -> Result<Answer, Trouble> {
        let answer = send(request.bearer_auth(key), SHORT).await?;
        if answer.is_good() { Ok(answer) } else { Err(trouble(&answer)) }
    }

    /// The last videos of the account, the newest first. This only reads.
    pub async fn on_account(&self, key: &str) -> Result<Vec<OnAccount>, Trouble> {
        let at = self.at(&format!("accounts/{}/posts", self.account.account_id));
        let request = self.tools.http.get(at).query(&[("limit", VIDEOS)]);
        let told = self.ask(key, request).await?.json();
        // Not the answer itself: the list of videos does not belong into the log.
        let Some(all) = told["data"].as_array() else {
            return Err(Trouble::new(Why::Refused, "an answer without a list of videos"));
        };
        let web = |value: &Value| {
            value.as_str().filter(|at| at.starts_with("https://")).map(ToOwned::to_owned)
        };
        let one = |post: &Value| OnAccount {
            text: post["message"].as_str().unwrap_or_default().trim().into(),
            at: post["createdTime"].as_str().and_then(|at| at.parse().ok()),
            link: web(&post["permalink"]).map(|at| bare(&at).to_owned()).unwrap_or_default(),
            picture: web(&post["picture"]),
        };
        Ok(all.iter().map(one).collect())
    }

    async fn post(&self, key: &str, id: &str) -> Result<Answer, Trouble> {
        self.ask(key, self.tools.http.get(self.at(&format!("posts/{id}")))).await
    }

    fn draft(&self, address: &str, video: &Video, text: &Text) -> Value {
        json!({
            "isDraft": true,
            "content": text.text,
            "mediaItems": [{ "type": "video", "url": address }],
            "platforms": [{
                "platform": "tiktok",
                "accountId": self.account.account_id,
                "platformOptions": {
                    "privacyLevel": "PUBLIC_TO_EVERYONE",
                    "allowComment": true,
                    "allowDuet": true,
                    "allowStitch": true,
                    // The person has watched this very video and pressed or planned it.
                    "contentPreviewConfirmed": true,
                    "expressConsentGiven": true,
                    "videoMadeWithAi": video.is_made_with_ai(),
                },
            }],
        })
    }

    async fn prepare(
        &self,
        key: &str,
        video: &Video,
        text: &Text,
        keep: Keep<'_>,
    ) -> Result<String, Trouble> {
        let shared = share(self.tools, video).await?;
        // They want a key at every new post. This one is never sent again: another press shares
        // the video at another address.
        let once = crate::video::print_of(shared.address.as_bytes());
        let request = self
            .tools
            .http
            .post(self.at("posts"))
            .header("Idempotency-Key", once)
            .json(&self.draft(&shared.address, video, text));
        let made = self.ask(key, request).await?;
        let told = made.json();
        let Some(id) = told["id"].as_str().filter(|_| told["status"] == "draft") else {
            return Err(Trouble::new(Why::Refused, made.told()));
        };
        kept(keep, id)?;
        Ok(id.into())
    }
}

impl Publish for Tiktok<'_> {
    /// A quarter of an hour. TikTok may work on a video for longer; then a person looks.
    const PACE: (Duration, usize) = (Duration::from_secs(15), 60);

    fn tools(&self) -> Tools<'_> {
        self.tools
    }

    fn written(&self) -> SystemTime {
        self.written
    }

    /// The key does not change. What TikTok has allowed is asked for with the account.
    async fn token(&self) -> Result<String, Trouble> {
        let key = &self.account.api_key;
        let at = self.at(&format!("accounts/{}", self.account.account_id));
        let request = self.tools.http.get(at).query(&[("include", "permissions")]);
        let answer = self.ask(key, request).await?;
        let told = answer.json();
        let is_there = told["platform"] == "tiktok" && told["status"] == "connected";
        if !is_there || told["needsReconnection"] == true {
            return Err(Trouble::new(Why::Login, answer.told()));
        }
        let granted = told["permissions"].as_array().into_iter().flatten();
        let granted: BTreeSet<String> = granted.filter_map(Value::as_str).map(Into::into).collect();
        permissions::TIKTOK.check(&granted)?;
        Ok(key.clone())
    }

    async fn publish(
        &self,
        before: Before,
        key: &str,
        video: &Video,
        text: &Text,
        keep: Keep<'_>,
    ) -> Result<Done, Failure> {
        let id = match self.prepare(key, video, text, keep).await {
            Ok(id) => id,
            Err(trouble) => return Err(before.failure(trouble)),
        };
        let publish = self
            .tools
            .http
            .patch(self.at(&format!("posts/{id}")))
            .bearer_auth(key)
            .json(&json!({ "isDraft": false, "publishNow": true }));
        let said = match send_out(before, publish).await {
            Err((Some(before), trouble)) => return Err(before.failure(trouble)),
            Err((None, trouble)) => trouble.answer,
            Ok(answer) => {
                if !answer.is_good()
                    && let Ok(post) = self.post(key, &id).await
                    && let Some(not_out) = NotOut::tiktok_refused(&answer, &post)
                {
                    return Err(not_out.into());
                }
                answer.told()
            }
        };
        let mut done = self.look(key, &id, said).await?;
        for _ in 0..LOOKS_FOR_LINK {
            if done.link.is_some() || done.note.is_some() {
                break;
            }
            tokio::time::sleep(self.tools.settings.wait(Self::PACE.0)).await;
            if let Look::Out(newer) = self.look_once(key, &id).await {
                done = newer;
            }
        }
        Ok(done)
    }

    async fn look_once(&self, key: &str, id: &str) -> Look {
        if id.is_empty() {
            // That address would list every post.
            return Look::Silent("no number was written down".into());
        }
        let post = match self.post(key, id).await {
            Ok(post) => post,
            Err(trouble) => return trouble.into(),
        };
        let one = &post.json()["platforms"][0];
        if one["status"] == "published" {
            // "TikTok accepted the post but Zernio got no public post id."
            let is_unsure = one["publicPostUnconfirmed"] == true;
            return Look::Out(Done {
                link: one["platformPostUrl"]
                    .as_str()
                    .filter(|l| !l.is_empty())
                    .map(|l| bare(l).into()),
                note: is_unsure.then_some(Note::NotSeenYet),
                answer: post.told(),
            });
        }
        if let Some(not_out) = NotOut::tiktok(&post) {
            return Look::Not(not_out);
        }
        // Once it was so for 72 minutes, and then the video was out.
        let is_working = post.json()["status"] == "publishing"
            && ["pending", "uploading", "processing", "publishing"]
                .iter()
                .any(|status| one["status"] == *status);
        if is_working { Look::Working(post.told()) } else { Look::Open(post.told()) }
    }
}
