//! What Instagram and Facebook have in common, the Graph API.

use std::collections::BTreeSet;

use reqwest::RequestBuilder;
use serde_json::Value;

use crate::accounts::Meta;
use crate::http::{Answer, SHORT, Silence, send};
use crate::permissions::Permissions;
use crate::{Failure, Tools, Why};

/// The codes are on
/// <https://developers.facebook.com/docs/instagram-platform/instagram-graph-api/reference/error-codes>
/// and <https://developers.facebook.com/docs/graph-api/guides/error-handling>.
pub fn failure(answer: &Answer) -> Failure {
    let mut failure = answer.failure();
    if answer.json()["error"]["code"] == 190 {
        failure.why = Why::Login;
    }
    failure
}

fn number(answer: &Answer, field: &str) -> i64 {
    answer.json()["error"][field].as_i64().unwrap_or_default()
}

/// The refusals of the publishing call after which nothing is out, as the documentation says. Every
/// other one leaves it open: "try again later" was seen with a video that was out.
/// - 190, the token is over, and 10 and 200 to 299, a permission is missing:
///   <https://developers.facebook.com/docs/graph-api/guides/error-handling>
/// - 2207042, the limit of the day, 2207050, the account is restricted, and 2207027, the video is not
///   ready: <https://developers.facebook.com/docs/instagram-platform/instagram-graph-api/reference/error-codes>
/// - 1363040, 1363127, 1363128 and 1363129, what the video is like:
///   <https://developers.facebook.com/docs/video-api/guides/reels-publishing/>
pub fn is_surely_refused(answer: &Answer) -> bool {
    !answer.is_broken()
        && (matches!(number(answer, "code"), 10 | 190 | 200..=299 | 1_363_040 | 1_363_127..=1_363_129)
            || matches!(
                number(answer, "error_subcode"),
                2_207_042 | 2_207_050 | 1_363_040 | 1_363_127..=1_363_129
            )
            || is_not_ready(answer))
}

/// "The media is not ready for publishing, please wait for a moment"
pub fn is_not_ready(answer: &Answer) -> bool {
    number(answer, "error_subcode") == 2_207_027
}

pub struct Graph<'a> {
    pub tools: Tools<'a>,
    pub account: Meta,
}

impl<'a> Graph<'a> {
    pub fn new(tools: Tools<'a>, account: Meta) -> Self {
        for secret in [&account.access_token, &account.app_secret] {
            tools.secrets.add(secret);
        }
        Self { tools, account }
    }

    /// In a step that puts nothing out. The token goes into the header, as in the example of
    /// <https://developers.facebook.com/docs/instagram-platform/content-publishing/>, because an
    /// address gets into logs.
    pub async fn ask(&self, token: &str, request: RequestBuilder) -> Result<Value, Failure> {
        let request = request.bearer_auth(token);
        let answer = send(request, SHORT).await.map_err(Silence::failure)?;
        if answer.is_good() { Ok(answer.json()) } else { Err(failure(&answer)) }
    }

    /// What the token may do, asked for with the token of the application, `<id>|<secret>`:
    /// <https://developers.facebook.com/docs/graph-api/reference/debug_token> and
    /// <https://developers.facebook.com/docs/facebook-login/guides/access-tokens>.
    pub async fn token(&self, permissions: &Permissions) -> Result<String, Failure> {
        let token = &self.account.access_token;
        let of_app = format!("{}|{}", self.account.app_id, self.account.app_secret);
        self.tools.secrets.add(&of_app);
        let at = format!("{}/debug_token", self.tools.settings.graph);
        let request = self.tools.http.get(at).query(&[("input_token", token)]);
        let told = self.ask(&of_app, request).await?;
        let about = &told["data"];
        if about["is_valid"] != true {
            return Err(Failure::certain(Why::Login, told.to_string()));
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
