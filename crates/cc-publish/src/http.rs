use std::time::Duration;

use reqwest::RequestBuilder;
use reqwest::header::HeaderMap;
use serde_json::Value;

use crate::proof::{Before, Trouble, Why};

/// For everything but a video.
pub const SHORT: Duration = Duration::from_secs(60);
/// A video of 300 MB at 2 Mbit/s takes 20 minutes.
pub const LONG: Duration = Duration::from_secs(30 * 60);

/// What a service has said. Nobody else can make one: it is what [`crate::proof`] believes.
pub struct Answer {
    status: u16,
    headers: HeaderMap,
    body: String,
}

impl Answer {
    pub const fn status(&self) -> u16 {
        self.status
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    pub const fn is_good(&self) -> bool {
        self.status >= 200 && self.status < 300
    }

    /// The service has a fault of its own; what it did is not known.
    pub const fn is_broken(&self) -> bool {
        self.status >= 500
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }

    /// For the log and the person who mends it. [`crate::Services`] takes the secrets out.
    pub fn told(&self) -> String {
        format!("HTTP {}: {}", self.status, self.body)
    }

    pub fn trouble(&self) -> Trouble {
        let why = match self.status {
            // The login is good, so connecting it again would not help.
            401 if self.body.contains("youtubeSignupRequired") => Why::NoChannel,
            401 => Why::Login,
            500.. => Why::Unreachable,
            _ => Why::Refused,
        };
        Trouble::new(why, self.told())
    }

    #[cfg(test)]
    pub fn for_test(status: u16, headers: &[(&'static str, &str)], body: &str) -> Self {
        let headers = headers.iter().map(|(name, value)| {
            (reqwest::header::HeaderName::from_static(name), value.parse().unwrap())
        });
        Self { status, headers: headers.collect(), body: body.into() }
    }
}

/// There is no answer.
struct Silence {
    /// The request never left.
    is_unsent: bool,
    what: String,
}

async fn exchange(request: RequestBuilder, within: Duration) -> Result<Answer, Silence> {
    let silent = |error: reqwest::Error| {
        // An address may have a token in it.
        let error = error.without_url();
        let is_unsent = error.is_connect() || error.is_builder();
        let source = std::error::Error::source(&error).map(|s| format!(": {s}"));
        Silence { is_unsent, what: format!("{error}{}", source.unwrap_or_default()) }
    };
    let answer = request.timeout(within).send().await.map_err(silent)?;
    let (status, headers) = (answer.status().as_u16(), answer.headers().clone());
    // An answer that breaks off in the middle is none.
    let body = answer.text().await.map_err(silent)?;
    Ok(Answer { status, headers, body })
}

pub async fn send(request: RequestBuilder, within: Duration) -> Result<Answer, Trouble> {
    let answer = exchange(request, within).await;
    answer.map_err(|silence| Trouble::new(Why::Unreachable, silence.what))
}

/// Sends the request that puts a video out, and so takes the proof that it is not. It comes back
/// only when there was no connection, so that nothing has left.
pub async fn send_out(
    before: Before,
    request: RequestBuilder,
) -> Result<Answer, (Option<Before>, Trouble)> {
    exchange(request, SHORT).await.map_err(|silence| {
        let trouble = Trouble::new(Why::Unreachable, silence.what);
        (silence.is_unsent.then_some(before), trouble)
    })
}

/// Only a good answer.
pub async fn ask(request: RequestBuilder) -> Result<Answer, Trouble> {
    let answer = send(request, SHORT).await?;
    if answer.is_good() { Ok(answer) } else { Err(answer.trouble()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_without_a_channel_is_no_bad_login() {
        let why = |body| Answer::for_test(401, &[], body).trouble().why;
        let told = r#"{"error": {"code": 401, "errors": [{"reason": "youtubeSignupRequired"}]}}"#;
        assert_eq!(why(told), Why::NoChannel);
        assert_eq!(why(r#"{"error": {"code": 401}}"#), Why::Login);
    }
}
