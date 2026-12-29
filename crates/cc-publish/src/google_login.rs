//! Connects YouTube: a person says yes on Google's own page.
//! <https://developers.google.com/identity/protocols/oauth2/native-app> (state, PKCE, the loopback
//! address) and <https://developers.google.com/identity/protocols/oauth2/web-server> (a public
//! address, `access_type` and `prompt`), read on 28.12.2026.
//!
//! The simpler login with a code on another device does not know `youtube.upload`, only `youtube`,
//! which can delete: <https://developers.google.com/youtube/v3/guides/auth/devices>.

use std::path::{Path, PathBuf};

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::digest::{SHA256, digest};
use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use cc_core::api::Purpose;
use serde_json::Value;

use crate::accounts::{Accounts, Google};
use crate::http::{SHORT, send};
use crate::permissions::Permissions;
use crate::proof::{Trouble, Why};
use crate::secrets::Secrets;
use crate::{Settings, Tools, client, permissions, session, youtube};

/// The application at Google, as Google gives it for download.
const CLIENT: &str = "youtube-client.json";

/// The file of a login and what it may do. Each has its own, and none does the work of another.
pub const fn of(purpose: Purpose) -> (&'static str, &'static Permissions) {
    match purpose {
        Purpose::Publish => ("youtube.json", &permissions::YOUTUBE),
        Purpose::Read => ("youtube-read.json", &permissions::YOUTUBE_READ),
        Purpose::Comment => ("youtube-comments.json", &permissions::YOUTUBE_COMMENTS),
    }
}

/// One try to connect.
pub struct GoogleLogin {
    purpose: Purpose,
    settings: Settings,
    accounts: PathBuf,
    client_id: String,
    client_secret: String,
    redirect: String,
    state: String,
    verifier: String,
}

fn random() -> Result<String, String> {
    let mut bytes = [0; 32];
    aws_lc_rs::rand::fill(&mut bytes).map_err(|_| "no random numbers")?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(bytes))
}

/// The id and the secret of the application at Google.
///
/// # Errors
/// When `youtube-client.json` is not in the folder with the logins.
pub fn application(accounts: &Path) -> Result<(String, String), String> {
    let at = accounts.join(CLIENT);
    let file = std::fs::read(&at).map_err(|error| format!("{}: {error}", at.display()))?;
    // The words of serde may repeat a secret.
    let file: Value = serde_json::from_slice(&file).map_err(|_| format!("{CLIENT} is no JSON"))?;
    let client = file.get("web").or_else(|| file.get("installed")).unwrap_or(&file);
    let text = |name: &str| {
        let text = client[name].as_str().map(ToOwned::to_owned);
        text.ok_or_else(|| format!("{CLIENT} has no {name}"))
    };
    Ok((text("client_id")?, text("client_secret")?))
}

impl GoogleLogin {
    /// `redirect` is where Google sends the person afterwards.
    ///
    /// # Errors
    /// When `youtube-client.json` is not in the folder with the logins.
    pub fn new(accounts: &Path, redirect: String, settings: Settings) -> Result<Self, String> {
        Self::with(Purpose::Publish, accounts, redirect, settings)
    }

    pub(crate) fn with(
        purpose: Purpose,
        accounts: &Path,
        redirect: String,
        settings: Settings,
    ) -> Result<Self, String> {
        let (client_id, client_secret) = application(accounts)?;
        Ok(Self {
            purpose,
            client_id,
            client_secret,
            accounts: accounts.into(),
            settings,
            redirect,
            state: random()?,
            verifier: random()?,
        })
    }

    #[must_use]
    pub const fn purpose(&self) -> Purpose {
        self.purpose
    }

    /// The page of Google where the person says yes.
    ///
    /// # Errors
    /// When the address of Google in the settings is none.
    pub fn address(&self) -> Result<String, String> {
        let challenge = digest(&SHA256, self.verifier.as_bytes());
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(challenge);
        let scope = of(self.purpose).1.needed.join(" ");
        let query = [
            ("client_id", &*self.client_id),
            ("redirect_uri", &self.redirect),
            ("response_type", "code"),
            // These and no other. `include_granted_scopes` is left out, so an older yes to more
            // is not added.
            ("scope", &scope),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("state", &self.state),
            // For a refresh token, also when somebody has said yes before.
            ("access_type", "offline"),
            // And the person chooses the channel, also when only one account is logged in.
            ("prompt", "select_account consent"),
        ];
        let address = reqwest::Url::parse_with_params(&self.settings.google_consent, query);
        Ok(address.map_err(|error| error.to_string())?.into())
    }

    /// Whether an answer belongs to this try. Anybody can call the address that we listen on.
    #[must_use]
    pub fn is_ours(&self, state: &str) -> bool {
        verify_slices_are_equal(state.as_bytes(), self.state.as_bytes()).is_ok()
    }

    /// Takes the login for `code`, looks at what it may do, and only then writes it down.
    ///
    /// # Errors
    /// In words without any secret. Nothing is written then.
    pub async fn finish(&self, state: &str, code: &str) -> Result<(), String> {
        let account = self.obtain(state, code).await.map_err(|trouble| match trouble.why {
            Why::TooMuch | Why::TooLittle => {
                format!("{} ({})", trouble.why.words(), trouble.answer)
            }
            _ => trouble.answer,
        })?;
        let accounts = Accounts::new(Some(self.accounts.clone()));
        accounts.keep_file(of(self.purpose).0, &account).map_err(|error| error.to_string())
    }

    /// The login for `code`, when it may do what it should and nothing more. The trouble has no
    /// secret in it.
    pub(crate) async fn obtain(&self, state: &str, code: &str) -> Result<Google, Trouble> {
        if !self.is_ours(state) {
            return Err(Trouble::new(Why::Refused, "this answer is not to our question"));
        }
        let http = client().map_err(|error| Trouble::new(Why::Unreachable, error.to_string()))?;
        let secrets = Secrets::default();
        for secret in [&*self.client_secret, &*self.verifier, code] {
            secrets.add(secret);
        }
        let at = format!("{}/token", self.settings.google_login);
        let request = http.post(at).form(&[
            ("client_id", &*self.client_id),
            ("client_secret", &self.client_secret),
            ("code", code),
            ("code_verifier", &self.verifier),
            ("grant_type", "authorization_code"),
            ("redirect_uri", &self.redirect),
        ]);
        let answer = send(request, SHORT).await.map_err(|trouble| trouble.cleaned(&secrets))?;
        let told = answer.json();
        let (Some(access), Some(refresh)) =
            (told["access_token"].as_str(), told["refresh_token"].as_str())
        else {
            return Err(answer.trouble().cleaned(&secrets));
        };
        secrets.add(access);
        secrets.add(refresh);
        let tools = Tools { http: &http, settings: &self.settings, secrets: &secrets };
        let checked = match self.purpose {
            Purpose::Publish => youtube::check(tools, access).await,
            purpose => session::check(tools, access, of(purpose).1).await,
        };
        checked.map_err(|trouble| trouble.cleaned(&secrets))?;
        Ok(Google {
            client_id: self.client_id.clone(),
            client_secret: self.client_secret.clone(),
            refresh_token: refresh.into(),
        })
    }
}
