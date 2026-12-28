//! Who comes, by the token of Cloudflare Access. Read on 28.12.2026:
//! <https://developers.cloudflare.com/cloudflare-one/access-controls/applications/http-apps/authorization-cookie/validating-json/>

use std::time::{Duration, Instant};

use axum::http::HeaderMap;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use tokio::sync::Mutex;

const HEADER: &str = "Cf-Access-Jwt-Assertion";
/// Unknown keys make us ask Cloudflare again, but not more often than this.
const AGAIN: Duration = Duration::from_secs(60);

/// Whose request it is.
pub enum Door {
    /// Everybody is this person. Only for work on this computer, `CC_LOCAL_DEV`.
    Open(String),
    Access(Access),
}

impl Door {
    /// The person's name, or nothing when they must not in.
    pub async fn who(&self, headers: &HeaderMap) -> Option<String> {
        match self {
            Self::Open(name) => Some(name.clone()),
            Self::Access(access) => {
                let token = headers.get(HEADER)?.to_str().ok()?;
                match access.check(token).await {
                    Ok(name) => Some(name),
                    Err(why) => {
                        tracing::warn!(why, "a token of Cloudflare Access was refused");
                        None
                    }
                }
            }
        }
    }
}

pub struct Access {
    team: String,
    audience: String,
    http: reqwest::Client,
    keys: Mutex<Option<(JwkSet, Instant)>>,
}

#[derive(Deserialize)]
struct Claims {
    /// A machine's token has none, and a machine publishes nothing.
    #[serde(default)]
    email: String,
}

impl Access {
    /// `team` is `https://<name>.cloudflareaccess.com`, `audience` the AUD tag of the application.
    ///
    /// # Errors
    /// When this computer cannot make an HTTPS connection at all.
    pub fn new(team: &str, audience: String) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build()?;
        let team = team.trim_end_matches('/').to_owned();
        Ok(Self { team, audience, http, keys: Mutex::default() })
    }

    async fn fetch(&self) -> Result<JwkSet, reqwest::Error> {
        let at = format!("{}/cdn-cgi/access/certs", self.team);
        self.http.get(at).send().await?.error_for_status()?.json().await
    }

    /// Cloudflare changes its key every six weeks, so one that we do not know is looked for.
    async fn key(&self, id: &str) -> Result<DecodingKey, String> {
        let mut keys = self.keys.lock().await;
        let of = |keys: &Option<(JwkSet, Instant)>| {
            let found = keys.as_ref()?.0.find(id)?;
            Some(DecodingKey::from_jwk(found).map_err(|error| error.to_string()))
        };
        if let Some(key) = of(&keys) {
            return key;
        }
        if keys.as_ref().is_none_or(|(_, at)| at.elapsed() > AGAIN) {
            let new = self.fetch().await.map_err(|e| format!("the keys of Cloudflare: {e}"))?;
            *keys = Some((new, Instant::now()));
        }
        of(&keys).unwrap_or_else(|| Err("signed with a key that Cloudflare does not have".into()))
    }

    async fn check(&self, token: &str) -> Result<String, String> {
        let id = decode_header(token).map_err(|e| e.to_string())?.kid.ok_or("no key is named")?;
        let key = self.key(&id).await?;
        let mut rules = Validation::new(Algorithm::RS256);
        rules.set_issuer(&[&self.team]);
        rules.set_audience(&[&self.audience]);
        rules.set_required_spec_claims(&["exp", "iss", "aud"]);
        rules.validate_nbf = true;
        let claims = decode::<Claims>(token, &key, &rules).map_err(|e| e.to_string())?.claims;
        if claims.email.is_empty() {
            Err("nobody's name is in it".into())
        } else {
            Ok(claims.email)
        }
    }
}
