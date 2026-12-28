use std::io::SeekFrom;
use std::path::Path;
use std::time::Duration;

use reqwest::header::{CONTENT_LENGTH, HeaderMap};
use reqwest::{Body, RequestBuilder};
use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
use tokio_util::io::ReaderStream;

use crate::{Failure, Why};

/// For everything but a video.
pub const SHORT: Duration = Duration::from_secs(60);
/// A video of 300 MB at 2 Mbit/s takes 20 minutes.
pub const LONG: Duration = Duration::from_secs(30 * 60);

pub struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: String,
}

impl Answer {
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

    /// For the log and the person who mends it.
    pub fn told(&self) -> String {
        let body: String = self.body.chars().take(600).collect();
        format!("HTTP {}: {body}", self.status)
    }

    /// When it is no good answer in a step that puts nothing out.
    pub fn failure(&self) -> Failure {
        let why = match self.status {
            401 => Why::Login,
            500.. => Why::Unreachable,
            _ => Why::Refused,
        };
        Failure::certain(why, self.told())
    }
}

/// There is no answer.
pub struct Silence {
    /// The request never left.
    pub is_unsent: bool,
    pub what: String,
}

impl Silence {
    /// In a step that puts nothing out.
    pub fn failure(self) -> Failure {
        Failure::certain(Why::Unreachable, self.what)
    }
}

pub async fn send(request: RequestBuilder, within: Duration) -> Result<Answer, Silence> {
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
    let body = answer.text().await.map_err(|e| Silence { is_unsent: false, ..silent(e) })?;
    Ok(Answer { status, headers, body })
}

/// Sends, in a step that puts nothing out: whatever goes wrong is certain.
pub async fn ask(request: RequestBuilder) -> Result<Answer, Failure> {
    let answer = send(request, SHORT).await.map_err(Silence::failure)?;
    if answer.is_good() { Ok(answer) } else { Err(answer.failure()) }
}

fn file(error: std::io::Error) -> Failure {
    Failure::certain(Why::File, error.to_string())
}

pub async fn size(video: &Path) -> Result<u64, Failure> {
    Ok(tokio::fs::metadata(video).await.map_err(file)?.len())
}

/// Puts `length` bytes of the video from `from` into the request, without holding them in memory.
pub async fn with_part(
    request: RequestBuilder,
    video: &Path,
    from: u64,
    length: u64,
) -> Result<RequestBuilder, Failure> {
    let mut open = tokio::fs::File::open(video).await.map_err(file)?;
    open.seek(SeekFrom::Start(from)).await.map_err(file)?;
    let part = ReaderStream::with_capacity(open.take(length), 256 * 1024);
    Ok(request.header(CONTENT_LENGTH, length).body(Body::wrap_stream(part)))
}
