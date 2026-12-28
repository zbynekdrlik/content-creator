use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

// None of these has `Debug`: they must not get into a log.

/// `youtube.json`
#[derive(Deserialize)]
pub struct Google {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
}

/// `instagram.json` and `facebook.json`
#[derive(Deserialize)]
pub struct Meta {
    /// The number of the Instagram account or of the Facebook page, not its name.
    pub account_id: String,
    pub access_token: String,
}

/// `tiktok.json`
#[derive(Serialize, Deserialize)]
pub struct Tiktok {
    pub client_key: String,
    pub client_secret: String,
    pub refresh_token: String,
}

/// The folder with the logins, a file for each service. It is read at every use, so an account
/// that was just connected counts at once.
pub struct Accounts(Option<PathBuf>);

impl Accounts {
    pub fn new(folder: Option<PathBuf>) -> Self {
        Self(folder)
    }

    fn read<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        let path = self.0.as_ref()?.join(name);
        let file = match std::fs::read(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::error!(name, %error, "the login cannot be read");
                return None;
            }
        };
        match serde_json::from_slice(&file) {
            Ok(account) => Some(account),
            Err(error) => {
                // The words of serde may repeat a value of the file, which is a secret.
                tracing::error!(
                    name,
                    line = error.line(),
                    "the login is not written as it should be"
                );
                None
            }
        }
    }

    pub fn youtube(&self) -> Option<Google> {
        self.read("youtube.json")
    }

    pub fn instagram(&self) -> Option<Meta> {
        self.read("instagram.json")
    }

    pub fn facebook(&self) -> Option<Meta> {
        self.read("facebook.json")
    }

    pub fn tiktok(&self) -> Option<Tiktok> {
        self.read("tiktok.json")
    }

    /// The whole file or nothing: half a login would be the end of it.
    pub fn keep_tiktok(&self, account: &Tiktok) -> std::io::Result<()> {
        let Some(folder) = &self.0 else {
            return Err(std::io::ErrorKind::NotFound.into());
        };
        let new = folder.join("tiktok.json.new");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&new)?;
        file.write_all(&serde_json::to_vec_pretty(account)?)?;
        file.sync_all()?;
        std::fs::rename(new, folder.join("tiktok.json"))
    }
}
