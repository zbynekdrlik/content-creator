//! One trait, four services.
//!
//! The one thing that matters here is what a failure says: `is_certain` means that nothing is out,
//! so another press is harmless. Whatever is not sure of that says so, and a person looks.

mod accounts;
mod facebook;
mod http;
mod instagram;
mod meta;
mod tiktok;
mod youtube;

use std::path::{Path, PathBuf};
use std::time::Duration;

use cc_core::{Service, Text};
use tokio::sync::Mutex;

use accounts::Accounts;

/// The clip is out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    pub link: Option<String>,
    pub note: Option<Note>,
    /// What the service answered.
    pub answer: String,
}

/// It is out, but not quite as it was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// YouTube keeps it from the public.
    NotPublic,
    /// Instagram left the text out.
    NoCaption,
    /// It waits in the inbox of the TikTok app.
    InInbox,
}

impl Note {
    #[must_use]
    pub const fn words(&self) -> &'static str {
        match self {
            Self::NotPublic => {
                "Video je na YouTube, ale nie je verejné. Viditeľnosť zmeníte v YouTube Studiu."
            }
            Self::NoCaption => {
                "Video je na Instagrame, ale bez popisu. Doplňte ho v aplikácii Instagram."
            }
            Self::InInbox => {
                "Video čaká v aplikácii TikTok medzi správami. Otvorte ho tam, vložte popis a zverejnite ho."
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// Nothing is out, for sure.
    pub is_certain: bool,
    pub why: Why,
    /// What the service answered, or what the network said.
    pub answer: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The login to the account does not count any more.
    Login,
    /// The service does not want it.
    Refused,
    /// No answer, or one that says that the service is broken.
    Unreachable,
    /// The file on our side.
    File,
}

impl Why {
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Login => "Účet treba znova pripojiť.",
            Self::Refused => "Služba video odmietla.",
            Self::Unreachable => "Služba neodpovedala.",
            Self::File => "Súbor s videom sa nedá prečítať.",
        }
    }
}

impl Failure {
    fn certain(why: Why, answer: impl Into<String>) -> Self {
        Self { is_certain: true, why, answer: answer.into() }
    }

    fn unknown(answer: impl Into<String>) -> Self {
        Self { is_certain: false, why: Why::Unreachable, answer: answer.into() }
    }
}

/// What one question about a video that may be out has found.
enum Look {
    Out(Done),
    Not(Failure),
    /// The service does not say yet, or did not answer.
    Open(String),
}

trait Publish {
    fn publish(
        &self,
        video: &Path,
        text: &Text,
    ) -> impl Future<Output = Result<Done, Failure>> + Send;
}

/// Where the services are and how they are used.
#[derive(Clone, Debug)]
pub struct Settings {
    pub youtube: String,
    pub google_login: String,
    /// Of Instagram and Facebook.
    pub graph: String,
    pub instagram_upload: String,
    pub facebook_upload: String,
    pub tiktok: String,
    /// `public`, `unlisted` or `private`.
    pub youtube_privacy: String,
    /// Shortens every wait. Only for tests.
    pub wait: Option<Duration>,
}

impl Settings {
    /// The real services.
    #[must_use]
    pub fn real() -> Self {
        Self {
            // https://developers.google.com/youtube/v3/guides/using_resumable_upload_protocol
            youtube: "https://www.googleapis.com".into(),
            // https://developers.google.com/identity/protocols/oauth2/web-server#offline
            google_login: "https://oauth2.googleapis.com".into(),
            // https://developers.facebook.com/docs/instagram-platform/content-publishing/
            graph: "https://graph.facebook.com/v27.0".into(),
            instagram_upload: "https://rupload.facebook.com/ig-api-upload/v27.0".into(),
            // https://developers.facebook.com/docs/video-api/guides/reels-publishing/
            facebook_upload: "https://rupload.facebook.com/video-upload/v27.0".into(),
            // https://developers.tiktok.com/doc/content-posting-api-reference-upload-video
            tiktok: "https://open.tiktokapis.com".into(),
            youtube_privacy: "public".into(),
            wait: None,
        }
    }

    /// Every service at one address, that of `cc-fake`. One setting for all, so that none of them
    /// is forgotten and stays the real one.
    #[must_use]
    pub fn all_at(base: &str) -> Self {
        Self {
            youtube: format!("{base}/youtube"),
            google_login: format!("{base}/google"),
            graph: format!("{base}/graph"),
            instagram_upload: format!("{base}/rupload/instagram"),
            facebook_upload: format!("{base}/rupload/facebook"),
            tiktok: format!("{base}/tiktok"),
            youtube_privacy: "public".into(),
            wait: Some(Duration::from_millis(20)),
        }
    }

    fn wait(&self, usual: Duration) -> Duration {
        self.wait.unwrap_or(usual)
    }
}

/// The services with the accounts that are connected.
pub struct Services {
    accounts: Accounts,
    settings: Settings,
    http: reqwest::Client,
    /// One clip at a time to each. TikTok gives a new login at every use, so two at once would
    /// take it from each other.
    busy: [Mutex<()>; 4],
}

impl Services {
    /// `accounts` is the folder with the logins; without it nothing is connected.
    ///
    /// # Errors
    /// When this computer cannot make an HTTPS connection at all.
    pub fn new(accounts: Option<PathBuf>, settings: Settings) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self { accounts: Accounts::new(accounts), settings, http, busy: Default::default() })
    }

    #[must_use]
    pub fn is_connected(&self, service: Service) -> bool {
        match service {
            Service::Youtube => self.accounts.youtube().is_some(),
            Service::Instagram => self.accounts.instagram().is_some(),
            Service::Facebook => self.accounts.facebook().is_some(),
            Service::Tiktok => self.accounts.tiktok().is_some(),
        }
    }

    /// Sends the clip out. It may take minutes.
    ///
    /// # Errors
    /// See [`Failure::is_certain`].
    pub async fn publish(
        &self,
        service: Service,
        video: &Path,
        text: &Text,
    ) -> Result<Done, Failure> {
        let _alone = self.busy[service as usize].lock().await;
        let gone = || Failure::certain(Why::Login, "the account is not connected");
        let (http, settings) = (&self.http, &self.settings);
        let result = match service {
            Service::Youtube => {
                let account = self.accounts.youtube().ok_or_else(gone)?;
                youtube::Youtube { http, settings, account }.publish(video, text).await
            }
            Service::Instagram => {
                let account = self.accounts.instagram().ok_or_else(gone)?;
                instagram::Instagram { http, settings, account }.publish(video, text).await
            }
            Service::Facebook => {
                let account = self.accounts.facebook().ok_or_else(gone)?;
                facebook::Facebook { http, settings, account }.publish(video, text).await
            }
            Service::Tiktok => {
                let account = self.accounts.tiktok().ok_or_else(gone)?;
                let accounts = &self.accounts;
                tiktok::Tiktok { http, settings, accounts, account }.publish(video, text).await
            }
        };
        match &result {
            Ok(done) => tracing::info!(service = service.key(), ?done, "published"),
            Err(failure) => tracing::warn!(service = service.key(), ?failure, "not published"),
        }
        result
    }
}
