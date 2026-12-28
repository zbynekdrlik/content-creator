//! What Instagram and Facebook have in common, the Graph API.

use serde_json::Value;

use crate::http::{Answer, SHORT, Silence, send};
use crate::{Failure, Why};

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

/// The refusals of the publishing call after which nothing is out, as the documentation says. Every
/// other one leaves it open: "try again later" was seen with a video that was out.
/// - 190, the token is over, and 10 and 200 to 299, a permission is missing:
///   <https://developers.facebook.com/docs/graph-api/guides/error-handling>
/// - 2207042, the limit of the day, 2207050, the account is restricted, and 2207027, the video is not
///   ready: <https://developers.facebook.com/docs/instagram-platform/instagram-graph-api/reference/error-codes>
/// - 1363040, 1363127, 1363128 and 1363129, what the video is like:
///   <https://developers.facebook.com/docs/video-api/guides/reels-publishing/>
pub fn is_surely_refused(answer: &Answer) -> bool {
    let error = &answer.json()["error"];
    let is = |field: &str| error[field].as_i64().unwrap_or_default();
    !answer.is_broken()
        && (matches!(is("code"), 10 | 190 | 200..=299 | 1363040 | 1363127..=1363129)
            || matches!(
                is("error_subcode"),
                2207027 | 2207042 | 2207050 | 1363040 | 1363127..=1363129
            ))
}

pub struct Graph<'a> {
    pub token: &'a str,
}

impl Graph<'_> {
    /// In a step that puts nothing out. The token goes into the header, as in the example of
    /// <https://developers.facebook.com/docs/instagram-platform/content-publishing/>, because an
    /// address gets into logs.
    pub async fn ask(&self, request: reqwest::RequestBuilder) -> Result<Value, Failure> {
        let request = request.bearer_auth(self.token);
        let answer = send(request, SHORT).await.map_err(Silence::failure)?;
        if answer.is_good() { Ok(answer.json()) } else { Err(failure(&answer)) }
    }
}
