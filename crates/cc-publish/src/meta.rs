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

/// A fault on their side comes with 400 too: `is_transient`, or -1, "Instagram server error".
pub fn is_their_fault(answer: &Answer) -> bool {
    let error = &answer.json()["error"];
    answer.is_broken() || error["is_transient"] == true || error["code"] == -1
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
