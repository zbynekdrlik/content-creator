//! One trait, four services.
//!
//! The one thing that matters here is what a failure says: `is_certain` means that nothing is out,
//! so another press is harmless. Whatever is not sure of that says so, and a person looks.
//!
//! There is no call that deletes or changes anything at a service, and a test holds the list of all
//! calls that there are.

mod accounts;
mod facebook;
mod google_login;
mod http;
mod instagram;
mod meta;
mod permissions;
mod secrets;
mod tiktok;
mod video;
mod youtube;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::PoisonError;
use std::time::{Duration, SystemTime};

use cc_core::{Service, Text, api::Connection};
use tokio::sync::Mutex;

use accounts::Accounts;
pub use google_login::GoogleLogin;
use secrets::Secrets;
pub use video::{Video, Videos};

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
    /// The login may do more than publish.
    TooMuch,
    /// The login may not publish.
    TooLittle,
    /// The service does not want it.
    Refused,
    /// No answer, or one that says that the service is broken.
    Unreachable,
    /// The file on our side.
    File,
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
            Self::Refused => "Služba video odmietla.",
            Self::Unreachable => "Služba neodpovedala.",
            Self::File => "Súbor s videom sa nedá prečítať alebo sa počas odosielania zmenil.",
            Self::TooLong => "Video je dlhšie ako 90 sekúnd a také Facebook ako reel neprijme.",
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

/// Writes down where the video is at the service, so that it can be asked for after a restart.
type Keep<'a> = &'a (dyn Fn(&str) -> Result<(), String> + Sync);

/// What every client works with.
#[derive(Clone, Copy)]
struct Tools<'a> {
    http: &'a reqwest::Client,
    settings: &'a Settings,
    secrets: &'a Secrets,
}

trait Publish: Sync {
    /// How long to wait between two looks, and how many there are.
    const PACE: (Duration, usize);

    fn tools(&self) -> Tools<'_>;

    /// A token whose permissions were asked for and are neither more nor less than they should be.
    fn token(&self) -> impl Future<Output = Result<String, Failure>> + Send;

    /// `keep` is called before anything can be seen by others.
    fn publish(
        &self,
        token: &str,
        video: &Video,
        text: &Text,
        keep: Keep,
    ) -> impl Future<Output = Result<Done, Failure>> + Send;

    /// Asks once. `place` is what was kept.
    fn look_once(&self, token: &str, place: &str) -> impl Future<Output = Look> + Send;

    /// Asks until the service says something or the patience is over.
    fn look(
        &self,
        token: &str,
        place: &str,
        lost: String,
    ) -> impl Future<Output = Result<Done, Failure>> + Send {
        async move {
            let mut last = lost;
            for _ in 0..Self::PACE.1 {
                match self.look_once(token, place).await {
                    Look::Out(done) => return Ok(done),
                    Look::Not(failure) => return Err(failure),
                    Look::Open(told) => last = told,
                }
                tokio::time::sleep(self.tools().settings.wait(Self::PACE.0)).await;
            }
            Err(Failure::unknown(last))
        }
    }
}

/// `keep`, in the words of a failure: nothing goes out that could not be found again.
fn kept(keep: Keep, place: &str) -> Result<(), Failure> {
    keep(place).map_err(|error| Failure::certain(Why::File, format!("not written down: {error}")))
}

fn untouched(video: &Video) -> Result<(), Failure> {
    if video.is_untouched() {
        Ok(())
    } else {
        Err(Failure::certain(Why::File, "the video was changed while it was uploaded"))
    }
}

/// Where the services are and how they are used.
#[derive(Clone, Debug)]
pub struct Settings {
    pub youtube: String,
    pub google_consent: String,
    pub google_login: String,
    /// Of Instagram and Facebook.
    pub graph: String,
    pub instagram_upload: String,
    pub facebook_upload: String,
    pub tiktok: String,
    /// `public`, `unlisted` or `private`.
    pub youtube_privacy: String,
    /// Its permission to publish can delete too, so it is off unless the owner says otherwise.
    pub is_facebook_on: bool,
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
            // https://developers.google.com/identity/protocols/oauth2/native-app
            google_consent: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            google_login: "https://oauth2.googleapis.com".into(),
            // https://developers.facebook.com/docs/instagram-platform/content-publishing/
            graph: "https://graph.facebook.com/v27.0".into(),
            instagram_upload: "https://rupload.facebook.com/ig-api-upload/v27.0".into(),
            // https://developers.facebook.com/docs/video-api/guides/reels-publishing/
            facebook_upload: "https://rupload.facebook.com/video-upload/v27.0".into(),
            // https://developers.tiktok.com/doc/content-posting-api-reference-upload-video
            tiktok: "https://open.tiktokapis.com".into(),
            youtube_privacy: "public".into(),
            is_facebook_on: false,
            wait: None,
        }
    }

    /// Every service at one address, that of `cc-fake`. One setting for all, so that none of them
    /// is forgotten and stays the real one.
    #[must_use]
    pub fn all_at(base: &str) -> Self {
        Self {
            youtube: format!("{base}/youtube"),
            google_consent: format!("{base}/google/consent"),
            google_login: format!("{base}/google"),
            graph: format!("{base}/graph"),
            instagram_upload: format!("{base}/rupload/instagram"),
            facebook_upload: format!("{base}/rupload/facebook"),
            tiktok: format!("{base}/tiktok"),
            youtube_privacy: "public".into(),
            is_facebook_on: false,
            wait: Some(Duration::from_millis(20)),
        }
    }

    fn wait(&self, usual: Duration) -> Duration {
        self.wait.unwrap_or(usual)
    }
}

fn client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

/// The services with the accounts that are connected.
pub struct Services {
    accounts: Accounts,
    settings: Settings,
    http: reqwest::Client,
    /// One clip at a time to each. TikTok gives a new login at every use, so two at once would
    /// take it from each other.
    busy: [Mutex<()>; 4],
    /// The logins that were refused for their permissions, by the time they were written.
    refused: std::sync::Mutex<BTreeMap<Service, (Option<SystemTime>, Why)>>,
}

/// Makes the client of a service from its login and runs `$run` with it.
macro_rules! with_client {
    ($services:ident, $service:ident, $tools:ident, $client:ident => $run:expr) => {{
        let gone = || Failure::certain(Why::Login, "the account is not connected");
        let accounts = &$services.accounts;
        match $service {
            Service::Youtube => {
                let account = accounts.read($service).ok_or_else(gone)?;
                let $client = youtube::Youtube::new($tools, account);
                $run
            }
            Service::Instagram => {
                let account = accounts.read($service).ok_or_else(gone)?;
                let $client = instagram::Instagram(meta::Graph::new($tools, account));
                $run
            }
            Service::Facebook => {
                let account = accounts.read($service).ok_or_else(gone)?;
                let $client = facebook::Facebook(meta::Graph::new($tools, account));
                $run
            }
            Service::Tiktok => {
                let account = accounts.read($service).ok_or_else(gone)?;
                let $client = tiktok::Tiktok::new($tools, accounts, account);
                $run
            }
        }
    }};
}

impl Services {
    /// `accounts` is the folder with the logins; without it nothing is connected.
    ///
    /// # Errors
    /// When this computer cannot make an HTTPS connection at all.
    pub fn new(accounts: Option<PathBuf>, settings: Settings) -> Result<Self, reqwest::Error> {
        Ok(Self {
            accounts: Accounts::new(accounts),
            settings,
            http: client()?,
            busy: Default::default(),
            refused: Default::default(),
        })
    }

    /// How it stands with the account.
    #[must_use]
    pub fn connection(&self, service: Service) -> Connection {
        if service == Service::Facebook && !self.settings.is_facebook_on {
            return Connection::ByHand;
        }
        if !self.accounts.is_there(service) {
            return Connection::None;
        }
        let refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        match refused.get(&service) {
            Some((written, why)) if *written == self.accounts.written(service) => {
                Connection::Refused(why.words().into())
            }
            _ => Connection::Ready,
        }
    }

    /// Asks what the login may do, and remembers one that may do too much or too little.
    ///
    /// # Errors
    /// When the login is not to be used.
    pub async fn check(&self, service: Service) -> Result<(), Failure> {
        self.run(service, async |tools| {
            with_client!(self, service, tools, client => self.token(service, &client).await)?;
            Ok(())
        })
        .await
    }

    /// Sends the clip out. It may take minutes. `keep` gets what [`Self::look`] needs later; it
    /// must not be shown to anybody.
    ///
    /// # Errors
    /// See [`Failure::is_certain`].
    pub async fn publish(
        &self,
        service: Service,
        video: &Video,
        text: &Text,
        keep: Keep<'_>,
    ) -> Result<Done, Failure> {
        let result = self
            .run(service, async |tools| {
                with_client!(self, service, tools, client => {
                    let token = self.token(service, &client).await?;
                    client.publish(&token, video, text, keep).await
                })
            })
            .await;
        match &result {
            Ok(done) => tracing::info!(service = service.key(), ?done, "published"),
            Err(failure) => tracing::warn!(service = service.key(), ?failure, "not published"),
        }
        result
    }

    /// Whether a video that was on its way is out: once, or until the service says something.
    ///
    /// # Errors
    /// As [`Self::publish`].
    pub async fn look(
        &self,
        service: Service,
        place: &str,
        is_patient: bool,
    ) -> Result<Done, Failure> {
        self.run(service, async |tools| {
            with_client!(self, service, tools, client => {
                let open = |failure: Failure| Failure::unknown(failure.answer);
                let token = self.token(service, &client).await.map_err(open)?;
                if is_patient {
                    client.look(&token, place, String::new()).await
                } else {
                    match client.look_once(&token, place).await {
                        Look::Out(done) => Ok(done),
                        Look::Not(failure) => Err(failure),
                        Look::Open(told) => Err(Failure::unknown(told)),
                    }
                }
            })
        })
        .await
    }

    async fn token(&self, service: Service, client: &impl Publish) -> Result<String, Failure> {
        let token = client.token().await;
        let mut refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        match &token {
            Err(failure) if matches!(failure.why, Why::TooMuch | Why::TooLittle) => {
                refused.insert(service, (self.accounts.written(service), failure.why));
            }
            _ => {
                refused.remove(&service);
            }
        }
        token
    }

    /// One at a time, and no secret in what comes out.
    async fn run<T: Cleaned>(
        &self,
        service: Service,
        work: impl AsyncFnOnce(Tools) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        if self.connection(service) == Connection::ByHand {
            return Err(Failure::certain(Why::Login, "this service is switched off"));
        }
        let _alone = self.busy[service as usize].lock().await;
        let secrets = Secrets::default();
        let tools = Tools { http: &self.http, settings: &self.settings, secrets: &secrets };
        match work(tools).await {
            Ok(done) => Ok(done.cleaned(&secrets)),
            Err(failure) => {
                let answer = secrets.clean(&failure.answer);
                Err(Failure { answer, ..failure })
            }
        }
    }
}

trait Cleaned {
    fn cleaned(self, secrets: &Secrets) -> Self;
}

impl Cleaned for () {
    fn cleaned(self, _: &Secrets) {}
}

impl Cleaned for Done {
    fn cleaned(self, secrets: &Secrets) -> Self {
        Self { answer: secrets.clean(&self.answer), ..self }
    }
}
