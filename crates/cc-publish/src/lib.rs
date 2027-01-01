//! One trait, four services.
//!
//! The one thing that matters here is what a failure says: when it is certain, nothing is out and
//! another press is harmless. How that can be said is in the module `proof`, and nowhere else.
//!
//! There is no call that deletes or changes anything at a service, and a test holds the list of all
//! calls that there are. What reads the numbers and what answers
//! comments are in `reading` and `comments`, each with a login and a list of its own.

mod accounts;
mod comments;
mod facebook;
mod google_login;
mod http;
mod instagram;
mod meta;
mod permissions;
mod proof;
mod reading;
mod secrets;
mod session;
mod share;
mod tiktok;
mod video;
mod youtube;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::PoisonError;
use std::time::{Duration, SystemTime};

use cc_core::api::{Connection, Purpose, Visibility};
use cc_core::{Service, Text};
use tokio::sync::Mutex;

use accounts::Accounts;
pub use comments::{Commenting, LONGEST_REPLY};
pub use google_login::GoogleLogin;
use proof::{Before, NotOut};
pub use proof::{Failure, Trouble, Why};
pub use reading::{Read, ReadVideo, Reading};
use secrets::Secrets;
use session::OwnLogin;
pub use session::{Grant, NoAnswer};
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
    /// TikTok has taken it, and nobody has seen it there yet.
    NotSeenYet,
}

impl Note {
    #[must_use]
    pub const fn words(&self) -> &'static str {
        match self {
            Self::NotPublic => {
                "Video je na YouTube, ale nie je verejné. Treba ho ešte zverejniť v YouTube Studiu."
            }
            Self::NoCaption => {
                "Video je na Instagrame, ale bez popisu. Doplňte ho v aplikácii Instagram."
            }
            Self::NotSeenYet => {
                "TikTok video prijal, ale ešte nepotvrdil, že je verejné. Pozrite sa naň v aplikácii TikTok."
            }
        }
    }
}

/// Why an account was not connected from the page.
#[derive(Debug)]
pub enum NotConnected {
    /// It is connected and works.
    Already,
    /// There is no login, or not one that we take.
    Login(Trouble),
    /// The login could not be written down.
    File(std::io::Error),
}

/// A video that is on an account, whoever has put it there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnAccount {
    pub text: String,
    pub at: Option<jiff::Timestamp>,
    /// Without anything after a `?`. Empty when it was not given.
    pub link: String,
    pub picture: Option<String>,
}

/// What one question about a video that may be out has found.
enum Look {
    Out(Done),
    Not(NotOut),
    /// The service has answered, and does not know yet.
    Open(String),
    /// It says that it still works on the video.
    Working(String),
    /// It could not be asked, or its answer says nothing about the video.
    Silent(String),
}

impl From<Trouble> for Look {
    fn from(trouble: Trouble) -> Self {
        Self::Silent(trouble.answer)
    }
}

/// What a person who waits gets to know from one question.
#[derive(Debug)]
pub enum Said {
    /// It is out, or surely not out.
    Sure(Result<Done, Failure>),
    /// The service has answered, and does not know.
    Open,
    /// The service says that it still works on it.
    Working,
    /// The service has not answered.
    Silent,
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

    /// When the login was written that this client uses.
    fn written(&self) -> SystemTime;

    /// A token whose permissions were asked for and are neither more nor less than they should be.
    fn token(&self) -> impl Future<Output = Result<String, Trouble>> + Send;

    /// `keep` is called before anything can be seen by others, and `before` is given away with the
    /// step that puts the video out.
    fn publish(
        &self,
        before: Before,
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
            let mut last = String::new();
            for _ in 0..Self::PACE.1 {
                match self.look_once(token, place).await {
                    Look::Out(done) => return Ok(done),
                    Look::Not(not_out) => return Err(not_out.into()),
                    Look::Open(told) | Look::Working(told) | Look::Silent(told) => last = told,
                }
                tokio::time::sleep(self.tools().settings.wait(Self::PACE.0)).await;
            }
            Err(Failure::unknown(format!("{lost} {last}").trim()))
        }
    }
}

/// Nothing goes out that could not be found again.
fn kept(keep: Keep, place: &str) -> Result<(), Trouble> {
    keep(place).map_err(|error| Trouble::new(Why::File, format!("not written down: {error}")))
}

fn untouched(video: &Video) -> Result<(), Trouble> {
    if video.is_untouched() {
        Ok(())
    } else {
        Err(Trouble::new(Why::File, "the video was changed while it was uploaded"))
    }
}

/// Where the services are and how they are used.
#[derive(Clone, Debug)]
pub struct Settings {
    pub youtube: String,
    /// Where YouTube is only read.
    pub youtube_data: String,
    pub youtube_analytics: String,
    pub google_consent: String,
    pub google_login: String,
    /// Of Instagram and Facebook.
    pub graph: String,
    pub facebook_upload: String,
    /// It publishes on TikTok for us.
    pub zernio: String,
    /// `public`, `unlisted` or `private`.
    pub youtube_privacy: String,
    /// The program that makes a public address for a file, with its arguments; the path of the file
    /// comes after them.
    pub share: Vec<String>,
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
            // https://developers.google.com/youtube/v3/docs/videos/list
            youtube_data: "https://youtube.googleapis.com".into(),
            // https://developers.google.com/youtube/analytics/reference/reports/query
            youtube_analytics: "https://youtubeanalytics.googleapis.com".into(),
            // https://developers.google.com/identity/protocols/oauth2/native-app
            google_consent: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            google_login: "https://oauth2.googleapis.com".into(),
            // https://developers.facebook.com/docs/instagram-platform/content-publishing/
            graph: "https://graph.facebook.com/v27.0".into(),
            // https://developers.facebook.com/docs/video-api/guides/reels-publishing/
            facebook_upload: "https://rupload.facebook.com/video-upload/v27.0".into(),
            // https://docs.zernio.com/v2
            zernio: "https://api.zernio.com/v2".into(),
            youtube_privacy: "public".into(),
            share: Vec::new(),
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
            youtube_data: format!("{base}/youtube-data"),
            youtube_analytics: format!("{base}/youtube-analytics"),
            google_consent: format!("{base}/google/consent"),
            google_login: format!("{base}/google"),
            graph: format!("{base}/graph"),
            facebook_upload: format!("{base}/rupload/facebook"),
            zernio: format!("{base}/zernio"),
            youtube_privacy: "public".into(),
            // `cc-fake` reads the file behind it.
            share: vec!["printf".into(), "https://files.invalid%s".into()],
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

/// For what is asked while a person waits.
const A_PERSON_WAITS: Duration = Duration::from_secs(20);

/// The services with the accounts that are connected.
pub struct Services {
    accounts: Accounts,
    settings: Settings,
    http: reqwest::Client,
    /// One clip at a time to each.
    busy: [Mutex<()>; Service::ALL.len()],
    /// The logins that were refused for their permissions, by the time they were written.
    refused: std::sync::Mutex<BTreeMap<Service, (Option<SystemTime>, Why)>>,
    /// The logins that do not count any more at the service itself, the same way.
    over: std::sync::Mutex<BTreeMap<Service, SystemTime>>,
    /// The numbers of what is out, with a login of its own that only reads.
    pub reading: Reading,
    /// The comments and our answers, with a login of its own too.
    pub commenting: Commenting,
}

/// Makes the client of a service from its login and runs `$run` with it.
macro_rules! with_client {
    ($services:ident, $service:ident, $tools:ident, $client:ident => $run:expr) => {{
        let gone = || Trouble::new(Why::Login, "the account is not connected");
        let accounts = &$services.accounts;
        match $service {
            Service::Youtube => {
                let (account, written) = accounts.read_at($service).ok_or_else(gone)?;
                let $client = youtube::Youtube::new($tools, account, written);
                $run
            }
            Service::Instagram => {
                let (account, written) = accounts.read_at($service).ok_or_else(gone)?;
                let $client = instagram::Instagram(meta::Graph::new($tools, account, written));
                $run
            }
            Service::Facebook | Service::Facebook2 => {
                let (account, written) = accounts.read_at($service).ok_or_else(gone)?;
                let $client = facebook::Facebook(meta::Graph::new($tools, account, written));
                $run
            }
            Service::Tiktok => {
                let (account, written) = accounts.read_at($service).ok_or_else(gone)?;
                let $client = tiktok::Tiktok::new($tools, account, written);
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
        let http = client()?;
        let own =
            |purpose| OwnLogin::new(purpose, accounts.clone(), settings.clone(), http.clone());
        Ok(Self {
            reading: Reading(own(Purpose::Read)),
            commenting: Commenting(own(Purpose::Comment)),
            accounts: Accounts::new(accounts),
            settings,
            http,
            busy: Default::default(),
            refused: Default::default(),
            over: Default::default(),
        })
    }

    /// Who sees what goes out.
    #[must_use]
    pub fn visibility(&self, service: Service) -> Visibility {
        match (service, &*self.settings.youtube_privacy) {
            (Service::Youtube, "private") => Visibility::Private,
            (Service::Youtube, "unlisted") => Visibility::Unlisted,
            _ => Visibility::Public,
        }
    }

    /// Whether a new login harms nobody: there is none, or the one that is there was refused or is
    /// over. Of a file that cannot be read nobody knows that.
    fn is_free(&self, service: Service) -> bool {
        let Some(written) = self.accounts.written(service) else { return true };
        let refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        let over = self.over.lock().unwrap_or_else(PoisonError::into_inner);
        refused.get(&service).is_some_and(|(at, _)| *at == Some(written))
            || over.get(&service) == Some(&written)
    }

    /// Whether the account can be connected from the page. Only YouTube, and only with the
    /// application at Google.
    #[must_use]
    pub fn can_connect(&self, service: Service) -> bool {
        let folder = self.accounts.folder().filter(|_| service == Service::Youtube);
        folder.is_some_and(|folder| google_login::application(folder).is_ok())
            && self.is_free(service)
    }

    /// Whether `note`, the words about an old press, asks for a login that is there by now.
    #[must_use]
    pub fn is_mended(&self, service: Service, note: &str) -> bool {
        let about_login = [Why::Login, Why::TooMuch, Why::TooLittle];
        // Only of YouTube is it known when a login is over.
        service == Service::Youtube
            && about_login.iter().any(|why| why.words() == note)
            && self.connection(service) == Connection::Ready
            && !self.is_free(service)
    }

    /// The login that is not for publishing.
    const fn own(&self, purpose: Purpose) -> Option<&OwnLogin> {
        match purpose {
            Purpose::Publish => None,
            Purpose::Read => Some(&self.reading.0),
            Purpose::Comment => Some(&self.commenting.0),
        }
    }

    /// One try to connect YouTube; `redirect` is where Google sends the person afterwards.
    ///
    /// # Errors
    /// When the account works, or there is no application at Google.
    pub async fn begin_connect(
        &self,
        purpose: Purpose,
        redirect: String,
    ) -> Result<GoogleLogin, NotConnected> {
        if let Some(own) = self.own(purpose) {
            return own.begin_connect(redirect);
        }
        let _alone = self.alone_to_connect().await?;
        let folder = self.accounts.folder().unwrap_or(std::path::Path::new(""));
        GoogleLogin::new(folder, redirect, self.settings.clone())
            .map_err(|error| NotConnected::File(std::io::Error::other(error)))
    }

    /// Ends a try with what Google has sent the person back with. A login that works is not
    /// replaced, also when it came there since the try began.
    ///
    /// # Errors
    /// Nothing is written then.
    pub async fn connect(
        &self,
        login: &GoogleLogin,
        state: &str,
        code: &str,
    ) -> Result<(), NotConnected> {
        if let Some(own) = self.own(login.purpose()) {
            return own.connect(login, state, code).await;
        }
        let _alone = self.alone_to_connect().await?;
        let written = self.accounts.written(Service::Youtube);
        let account = login.obtain(state, code).await.map_err(NotConnected::Login)?;
        // The command `connect-youtube` may have been quicker.
        if self.accounts.written(Service::Youtube) != written {
            return Err(NotConnected::Already);
        }
        self.accounts.keep(Service::Youtube, &account).map_err(NotConnected::File)
    }

    /// As long as this is held nobody else connects YouTube. Google is asked about the login that is
    /// there: it may have come back to life.
    async fn alone_to_connect(&self) -> Result<tokio::sync::MutexGuard<'_, ()>, NotConnected> {
        let service = Service::Youtube;
        // Before the lock: while a video goes out, which takes long, the login works.
        if !self.is_free(service) {
            return Err(NotConnected::Already);
        }
        let alone = self.busy[service as usize].lock().await;
        let is_there = self.accounts.written(service).is_some();
        if is_there && self.check_alone(service).await.is_ok() || !self.is_free(service) {
            return Err(NotConnected::Already);
        }
        Ok(alone)
    }

    /// How it stands with the account.
    #[must_use]
    pub fn connection(&self, service: Service) -> Connection {
        if service.is_facebook() && !self.settings.is_facebook_on {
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

    fn usable(&self, service: Service) -> Result<(), Trouble> {
        let why = match self.connection(service) {
            Connection::ByHand => "this service is switched off",
            Connection::None => "the account is not connected",
            // One that was refused is asked again: it may have been connected anew.
            Connection::Ready | Connection::Refused(_) => return Ok(()),
        };
        Err(Trouble::new(Why::Login, why))
    }

    /// Asks what the login may do, and remembers one that may do too much or too little.
    ///
    /// # Errors
    /// When the login is not to be used.
    pub async fn check(&self, service: Service) -> Result<(), Trouble> {
        let _alone = self.busy[service as usize].lock().await;
        self.check_alone(service).await
    }

    /// The same for whoever holds the service already.
    async fn check_alone(&self, service: Service) -> Result<(), Trouble> {
        let secrets = Secrets::default();
        let tools = self.tools(&secrets);
        let check = async {
            self.usable(service)?;
            with_client!(self, service, tools, client => self.token(service, &client).await)?;
            Ok(())
        };
        check.await.map_err(|trouble: Trouble| trouble.cleaned(&secrets))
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
        let (_alone, secrets) = (self.busy[service as usize].lock().await, Secrets::default());
        let tools = self.tools(&secrets);
        // The only one for this press.
        let before = Before::new();
        let publish = async {
            if let Err(trouble) = self.usable(service) {
                return Err(before.failure(trouble));
            }
            with_client!(self, service, tools, client => {
                match self.token(service, &client).await {
                    Ok(token) => client.publish(before, &token, video, text, keep).await,
                    Err(trouble) => Err(before.failure(trouble)),
                }
            })
        };
        let result = cleaned(publish.await, &secrets);
        match &result {
            Ok(done) => tracing::info!(service = service.key(), ?done, "published"),
            Err(failure) => tracing::warn!(service = service.key(), ?failure, "not published"),
        }
        result
    }

    /// Whether a video that was on its way is out, until the service says something.
    ///
    /// # Errors
    /// Certain only when the service says that it is not out. Trouble of our own, such as a login
    /// that is gone, is unknown.
    pub async fn look(&self, service: Service, place: &str) -> Result<Done, Failure> {
        let (_alone, secrets) = (self.busy[service as usize].lock().await, Secrets::default());
        let tools = self.tools(&secrets);
        let look = async {
            self.usable(service)?;
            with_client!(self, service, tools, client => {
                let token = self.token(service, &client).await?;
                client.look(&token, place, String::new()).await
            })
        };
        cleaned(look.await, &secrets)
    }

    /// The same with one question, for somebody who waits. Nothing when the service is busy with
    /// another clip and was not asked.
    pub async fn look_now(&self, service: Service, place: &str) -> Option<Said> {
        let _alone = self.busy[service as usize].try_lock().ok()?;
        let secrets = Secrets::default();
        let tools = self.tools(&secrets);
        let look = async {
            self.usable(service)?;
            with_client!(self, service, tools, client => {
                let token = self.token(service, &client).await?;
                Ok(client.look_once(&token, place).await)
            })
        };
        let result = match look.await.unwrap_or_else(|trouble: Trouble| trouble.into()) {
            Look::Out(done) => Ok(done),
            Look::Not(not_out) => Err(not_out.into()),
            Look::Open(_) => return Some(Said::Open),
            Look::Working(_) => return Some(Said::Working),
            Look::Silent(told) => {
                let told = secrets.clean(&told);
                tracing::warn!(service = service.key(), told, "no answer about a video");
                return Some(Said::Silent);
            }
        };
        Some(Said::Sure(cleaned(result, &secrets)))
    }

    /// The last videos on the account of TikTok, the newest first. It only reads, so it does not wait
    /// for a clip that is on its way.
    ///
    /// # Errors
    /// When they are not known.
    pub async fn on_tiktok(&self) -> Result<Vec<OnAccount>, Trouble> {
        let (secrets, service) = (Secrets::default(), Service::Tiktok);
        let ask = async {
            self.usable(service)?;
            let (account, written) = self
                .accounts
                .read_at(service)
                .ok_or_else(|| Trouble::new(Why::Login, "the account is not connected"))?;
            let client = tiktok::Tiktok::new(self.tools(&secrets), account, written);
            let token = self.token(service, &client).await?;
            client.on_account(&token).await
        };
        let late = |_| Err(Trouble::new(Why::Unreachable, "no list of videos in time"));
        tokio::time::timeout(A_PERSON_WAITS, ask)
            .await
            .unwrap_or_else(late)
            .map_err(|trouble: Trouble| trouble.cleaned(&secrets))
    }

    async fn token(&self, service: Service, client: &impl Publish) -> Result<String, Trouble> {
        let token = client.token().await;
        let mut refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        let mut over = self.over.lock().unwrap_or_else(PoisonError::into_inner);
        match &token {
            Err(trouble) if trouble.is_over => {
                over.insert(service, client.written());
            }
            Err(trouble) if matches!(trouble.why, Why::TooMuch | Why::TooLittle) => {
                // Of the login that was asked about: another one may lie there by now.
                refused.insert(service, (Some(client.written()), trouble.why));
            }
            // An answer that says nothing about the permissions changes nothing.
            Err(_) => {}
            Ok(_) => {
                refused.remove(&service);
                over.remove(&service);
            }
        }
        token
    }

    const fn tools<'a>(&'a self, secrets: &'a Secrets) -> Tools<'a> {
        Tools { http: &self.http, settings: &self.settings, secrets }
    }
}

/// No secret in what comes out.
fn cleaned(result: Result<Done, Failure>, secrets: &Secrets) -> Result<Done, Failure> {
    match result {
        Ok(done) => Ok(Done { answer: secrets.clean(&done.answer), ..done }),
        Err(failure) => Err(failure.cleaned(secrets)),
    }
}
