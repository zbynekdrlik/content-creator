//! What Instagram and Facebook have in common, the Graph API.

use std::collections::BTreeSet;
use std::time::SystemTime;

use reqwest::RequestBuilder;
use serde_json::Value;

use crate::accounts::Meta;
use crate::http::{Answer, LONG, SHORT, send};
use crate::permissions::Permissions;
use crate::proof::{Trouble, Why};
use crate::video::Gate;
use crate::{Tools, Video, untouched};

/// The codes are on
/// <https://developers.facebook.com/docs/instagram-platform/instagram-graph-api/reference/error-codes>
/// and <https://developers.facebook.com/docs/graph-api/guides/error-handling>.
fn trouble(answer: &Answer) -> Trouble {
    let mut trouble = answer.trouble();
    if answer.json()["error"]["code"] == 190 {
        trouble.why = Why::Login;
    }
    trouble
}

/// "The media is not ready for publishing, please wait for a moment"
pub fn is_not_ready(answer: &Answer) -> bool {
    answer.json()["error"]["error_subcode"] == 2_207_027
}

pub struct Graph<'a> {
    pub tools: Tools<'a>,
    pub account: Meta,
    pub written: SystemTime,
}

impl<'a> Graph<'a> {
    pub fn new(tools: Tools<'a>, account: Meta, written: SystemTime) -> Self {
        for secret in [&account.access_token, &account.app_secret] {
            tools.secrets.add(secret);
        }
        Self { tools, account, written }
    }

    /// Only a good answer. The token goes into the header, as in the example of
    /// <https://developers.facebook.com/docs/instagram-platform/content-publishing/>, because an
    /// address gets into logs.
    pub async fn ask(&self, token: &str, request: RequestBuilder) -> Result<Answer, Trouble> {
        let answer = send(request.bearer_auth(token), SHORT).await?;
        if answer.is_good() { Ok(answer) } else { Err(trouble(&answer)) }
    }

    /// Sends the whole video to `rupload.facebook.com`, where nobody sees it yet.
    pub async fn upload(&self, token: &str, at: String, video: &Video) -> Result<(), Trouble> {
        let request = self
            .tools
            .http
            .post(at)
            .header("Authorization", format!("OAuth {token}"))
            .header("Content-Type", "application/octet-stream")
            .header("offset", 0)
            .header("file_size", video.size());
        // No proof lies at this gate: another call puts the video out.
        let sent = send(video.put_into(request, 0, video.size(), &Gate::new(None)), LONG).await;
        // First, because a changed file is why it broke off.
        untouched(video)?;
        let answer = sent?;
        if answer.is_good() && answer.json()["success"] == true {
            Ok(())
        } else {
            Err(trouble(&answer))
        }
    }

    /// What the token may do, asked for with the token of the application, `<id>|<secret>`:
    /// <https://developers.facebook.com/docs/graph-api/reference/debug_token> and
    /// <https://developers.facebook.com/docs/facebook-login/guides/access-tokens>.
    pub async fn token(&self, permissions: &Permissions) -> Result<String, Trouble> {
        let token = &self.account.access_token;
        let of_app = format!("{}|{}", self.account.app_id, self.account.app_secret);
        self.tools.secrets.add(&of_app);
        let at = format!("{}/debug_token", self.tools.settings.graph);
        let request = self.tools.http.get(at).query(&[("input_token", token)]);
        let told = self.ask(&of_app, request).await?.json();
        let about = &told["data"];
        if about["is_valid"] != true {
            return Err(Trouble::new(Why::Login, told.to_string()));
        }
        let names = |list: &Value, name: fn(&Value) -> Option<&str>| -> BTreeSet<String> {
            list.as_array().into_iter().flatten().filter_map(name).map(Into::into).collect()
        };
        let mut granted = names(&about["scopes"], Value::as_str);
        // The same for single accounts.
        granted.extend(names(&about["granular_scopes"], |one| one["scope"].as_str()));
        permissions.check(&granted)?;
        Ok(token.clone())
    }
}
