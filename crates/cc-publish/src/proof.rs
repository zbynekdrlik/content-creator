//! What may be said about a video that did not go out as it should.
//!
//! Another press is allowed only when the video is surely not out, and a mistake in that puts it
//! out twice. So it is not a flag that a branch sets: "not out" exists only as a value made here.
//!
//! - [`Before`] is the proof that the step which puts the video out has not been taken. There is
//!   one for each press, it cannot be copied, and that step takes it away. Whoever still has it may
//!   say [`Before::failure`]. A question about an older video never has one.
//! - [`NotOut`] is made from an answer of the service that says so. An [`Answer`] is made only by
//!   the module `http`, from what came over the network.
//!
//! Everything else is unknown: a [`Trouble`] becomes a [`Failure`] with `?`, and that one is
//! unknown. A branch that is new or forgotten is so too.

use std::time::{Duration, Instant};

use serde_json::Value;

use crate::http::Answer;
use crate::secrets::Secrets;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The login to the account does not count any more, or there is none.
    Login,
    /// The login may do more than publish.
    TooMuch,
    /// The login may not publish.
    TooLittle,
    /// The Google account has no channel on YouTube.
    NoChannel,
    /// The service does not want it.
    Refused,
    /// No answer, or one that makes no sense.
    Unreachable,
    /// The file on our side.
    File,
    /// There is no public address from which the service could fetch the video.
    Link,
    /// Facebook takes no reel as long as this.
    TooLong,
}

impl Why {
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Login => "Účet treba znova pripojiť.",
            Self::TooMuch => {
                "Pripojenie účtu smie viac než len nahrávať videá, preto sa nepoužije. Účet treba pripojiť znova iba s povolením na nahrávanie."
            }
            Self::TooLittle => {
                "Pripojeniu účtu chýba povolenie na nahrávanie. Účet treba pripojiť znova."
            }
            Self::NoChannel => {
                "Pripojený účet Google nemá na YouTube kanál. Zrušte mu prístup na myaccount.google.com/connections a pripojte ten, ktorý kanál má."
            }
            Self::Refused => "Služba video odmietla.",
            Self::Unreachable => "Služba neodpovedala.",
            Self::File => "Súbor s videom sa nedá prečítať alebo sa počas odosielania zmenil.",
            Self::Link => "Nepodarilo sa pripraviť odkaz, z ktorého si Instagram video stiahne.",
            Self::TooLong => "Video je dlhšie ako 90 sekúnd a také Facebook ako reel neprijme.",
        }
    }
}

/// Something went wrong. It says nothing about whether the video is out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trouble {
    pub why: Why,
    /// What the service answered, or what the network said.
    pub answer: String,
    /// The service has said that this very login does not count, and never will again.
    pub(crate) is_over: bool,
}

impl Trouble {
    pub(crate) fn new(why: Why, answer: impl Into<String>) -> Self {
        Self { why, answer: answer.into(), is_over: false }
    }

    pub(crate) fn cleaned(self, secrets: &Secrets) -> Self {
        Self { answer: secrets.clean(&self.answer), ..self }
    }
}

/// The video did not go out, or nobody knows. Which of them it is can only be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    is_certain: bool,
    trouble: Trouble,
}

impl Failure {
    /// Nobody knows whether the video is out.
    #[must_use]
    pub fn unknown(answer: impl Into<String>) -> Self {
        Trouble::new(Why::Unreachable, answer).into()
    }

    /// Nothing is out, so another press is harmless.
    #[must_use]
    pub const fn is_certain(&self) -> bool {
        self.is_certain
    }

    #[must_use]
    pub const fn why(&self) -> Why {
        self.trouble.why
    }

    #[must_use]
    pub fn answer(&self) -> &str {
        &self.trouble.answer
    }

    pub(crate) fn cleaned(self, secrets: &Secrets) -> Self {
        Self { trouble: self.trouble.cleaned(secrets), ..self }
    }
}

impl From<Trouble> for Failure {
    fn from(trouble: Trouble) -> Self {
        Self { is_certain: false, trouble }
    }
}

impl From<NotOut> for Failure {
    fn from(NotOut(trouble): NotOut) -> Self {
        Self { is_certain: true, trouble }
    }
}

/// The step that puts the video out has not been taken: see the top of this file.
pub struct Before(());

impl Before {
    /// Only for [`crate::Services::publish`], at the beginning of a press.
    pub(crate) const fn new() -> Self {
        Self(())
    }

    /// Nothing is out, whatever went wrong.
    pub(crate) fn failure(&self, trouble: Trouble) -> Failure {
        Failure { is_certain: true, trouble }
    }
}

/// An answer of the service says that the video is not out and will not be.
#[derive(Debug)]
pub struct NotOut(Trouble);

impl NotOut {
    fn says(answer: &Answer) -> Self {
        Self(Trouble::new(Why::Refused, answer.told()))
    }

    /// The container is in `ERROR`, "failed to complete the publishing process", or `EXPIRED`, "not
    /// published within 24 hours":
    /// <https://developers.facebook.com/docs/instagram-platform/content-publishing/>
    pub(crate) fn instagram(status: &Answer) -> Option<Self> {
        let code = &status.good()?["status_code"];
        (code == "ERROR" || code == "EXPIRED").then(|| Self::says(status))
    }

    /// The video is in `error`, `expired` or `upload_failed`, or one of its phases in `error`, and
    /// it is not published:
    /// <https://developers.facebook.com/docs/video-api/guides/reels-publishing/>
    pub(crate) fn facebook(status: &Answer) -> Option<Self> {
        let told = status.good()?;
        let (all, publishing) = (&told["status"], &told["status"]["publishing_phase"]);
        let is_over =
            ["error", "expired", "upload_failed"].iter().any(|s| all["video_status"] == *s)
                || all["processing_phase"]["status"] == "error"
                || publishing["status"] == "error"
                || publishing["publish_status"] == "error";
        let is_out = publishing["publish_status"] == "published";
        (is_over && !is_out).then(|| Self::says(status))
    }

    /// `FAILED`, "the process failed":
    /// <https://developers.tiktok.com/doc/content-posting-api-reference-get-video-status>
    pub(crate) fn tiktok(status: &Answer) -> Option<Self> {
        let told = status.good()?;
        let is_failed = told["error"]["code"] == "ok" && told["data"]["status"] == "FAILED";
        is_failed.then(|| Self::says(status))
    }

    /// The upload has ended with a video in `failed` or `rejected`:
    /// <https://developers.google.com/youtube/v3/docs/videos#status.uploadStatus>
    pub(crate) fn youtube(video: &Answer) -> Option<Self> {
        let status = &video.good()?["status"]["uploadStatus"];
        (status == "failed" || status == "rejected").then(|| Self::says(video))
    }

    /// Twice, some time apart, the upload had the same bytes and not all: nobody sends any more, and
    /// an unfinished upload is no video. `apart` is a minute; one answer alone may be older than the
    /// bytes that are still under way.
    pub(crate) fn youtube_stands_still(
        first: &Count,
        now: &Count,
        apart: Duration,
    ) -> Option<Self> {
        let is_still = first.bytes == now.bytes
            && now.bytes < now.size
            && first.size == now.size
            && now.at.saturating_duration_since(first.at) >= apart;
        let told = format!("{} of {} bytes, twice", now.bytes, now.size);
        is_still.then(|| Self(Trouble::new(Why::Unreachable, told)))
    }
}

/// How many bytes YouTube says that it has: 308, and "Range: bytes=0-999" for a thousand, or no
/// such header for none.
/// <https://developers.google.com/youtube/v3/guides/using_resumable_upload_protocol>
pub struct Count {
    bytes: u64,
    size: u64,
    at: Instant,
}

impl Count {
    pub(crate) fn read(answer: &Answer, size: u64) -> Option<Self> {
        if answer.status() != 308 {
            return None;
        }
        let bytes = match answer.header("range") {
            None => 0,
            // One that we cannot read is no count.
            Some(range) => range.rsplit_once('-')?.1.parse::<u64>().ok()?.checked_add(1)?,
        };
        Some(Self { bytes, size, at: Instant::now() })
    }

    pub(crate) const fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) const fn is_whole(&self) -> bool {
        self.bytes >= self.size
    }

    pub(crate) const fn is_as(&self, other: &Self) -> bool {
        self.bytes == other.bytes
    }
}

impl Answer {
    /// The content of a good answer. A bad one says nothing about a video.
    fn good(&self) -> Option<Value> {
        self.is_good().then(|| self.json())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, body: &str) -> Answer {
        Answer::for_test(status, &[], body)
    }

    #[test]
    fn whatever_is_not_proved_is_unknown() {
        let trouble = Trouble::new(Why::Refused, "x");
        assert!(!Failure::from(trouble.clone()).is_certain());
        assert!(!Failure::unknown("x").is_certain());
        assert!(Before::new().failure(trouble).is_certain());
    }

    #[test]
    fn only_these_answers_prove_it() {
        type Read = fn(&Answer) -> Option<NotOut>;
        let cases: [(Read, &[&str], &[&str]); 4] = [
            (
                NotOut::instagram,
                &[r#"{"status_code":"ERROR"}"#, r#"{"status_code":"EXPIRED"}"#],
                &[r#"{"status_code":"FINISHED"}"#, r#"{"status_code":"PUBLISHED"}"#, "{}", "x"],
            ),
            (
                NotOut::facebook,
                &[
                    r#"{"status":{"video_status":"expired"}}"#,
                    r#"{"status":{"processing_phase":{"status":"error"}}}"#,
                    r#"{"status":{"publishing_phase":{"publish_status":"error"}}}"#,
                ],
                &[
                    r#"{"status":{"video_status":"ready"}}"#,
                    r#"{"status":{"video_status":"error","publishing_phase":{"publish_status":"published"}}}"#,
                    "{}",
                ],
            ),
            (
                NotOut::tiktok,
                &[r#"{"error":{"code":"ok"},"data":{"status":"FAILED"}}"#],
                &[
                    r#"{"error":{"code":"internal"},"data":{"status":"FAILED"}}"#,
                    r#"{"error":{"code":"ok"},"data":{"status":"PROCESSING_UPLOAD"}}"#,
                ],
            ),
            (
                NotOut::youtube,
                &[r#"{"status":{"uploadStatus":"rejected"}}"#],
                &[r#"{"status":{"uploadStatus":"uploaded"}}"#, "{}"],
            ),
        ];
        for (read, not_out, open) in cases {
            for body in not_out {
                assert!(read(&answer(200, body)).is_some(), "{body}");
                // The same words with an error are no status.
                assert!(read(&answer(500, body)).is_none() && read(&answer(400, body)).is_none());
            }
            for body in open {
                assert!(read(&answer(200, body)).is_none(), "{body}");
            }
        }
    }

    #[test]
    fn bytes_have_to_stand_still_for_a_minute() {
        let minute = Duration::from_secs(60);
        let start = Instant::now();
        let count =
            |bytes, seconds| Count { bytes, size: 100, at: start + Duration::from_secs(seconds) };
        let is_proved = |a: Count, b: Count| NotOut::youtube_stands_still(&a, &b, minute).is_some();
        assert!(is_proved(count(50, 0), count(50, 60)));
        assert!(!is_proved(count(50, 0), count(50, 59)));
        assert!(!is_proved(count(50, 0), count(51, 90)));
        assert!(!is_proved(count(100, 0), count(100, 90)), "every byte is there");
        assert!(!is_proved(count(50, 90), count(50, 0)));
    }

    #[test]
    fn a_count_is_read_from_a_308_alone() {
        let read = |status, range: &[(&'static str, &str)]| {
            Count::read(&Answer::for_test(status, range, ""), 100).map(|count| count.bytes)
        };
        assert_eq!(read(308, &[("range", "bytes=0-49")]), Some(50));
        assert_eq!(read(308, &[]), Some(0));
        assert_eq!(read(308, &[("range", "bytes=x")]), None);
        assert_eq!(read(200, &[("range", "bytes=0-49")]), None);
    }
}
