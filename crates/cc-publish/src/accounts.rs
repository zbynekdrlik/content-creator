use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use cc_core::Service;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

// None of these has `Debug`: they must not get into a log.

/// `youtube.json`
#[derive(Serialize, Deserialize)]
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
    /// Of the application; only with them does Meta say what the token may do.
    pub app_id: String,
    pub app_secret: String,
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

fn name(service: Service) -> String {
    format!("{}.json", service.key())
}

impl Accounts {
    pub fn new(folder: Option<PathBuf>) -> Self {
        Self(folder)
    }

    pub fn read<T: DeserializeOwned>(&self, service: Service) -> Option<T> {
        let name = name(service);
        let file = match std::fs::read(self.0.as_ref()?.join(&name)) {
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

    pub fn is_there(&self, service: Service) -> bool {
        match service {
            Service::Youtube => self.read::<Google>(service).is_some(),
            Service::Instagram | Service::Facebook => self.read::<Meta>(service).is_some(),
            Service::Tiktok => self.read::<Tiktok>(service).is_some(),
        }
    }

    /// When the login was written; another one has another time.
    pub fn written(&self, service: Service) -> Option<SystemTime> {
        std::fs::metadata(self.0.as_ref()?.join(name(service))).ok()?.modified().ok()
    }

    pub fn keep(&self, service: Service, account: &impl Serialize) -> std::io::Result<()> {
        let folder = self.0.as_ref().ok_or(std::io::ErrorKind::NotFound)?;
        keep(folder, &name(service), account)
    }
}

/// Only its owner can read it, and it is there whole or not at all: half a login would be the end
/// of it.
pub fn keep(folder: &Path, name: &str, account: &impl Serialize) -> std::io::Result<()> {
    let new = folder.join(format!("{name}.new"));
    // One that was left behind may be open to others.
    match std::fs::remove_file(&new) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file =
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
    file.write_all(&serde_json::to_vec_pretty(account)?)?;
    file.sync_all()?;
    std::fs::rename(new, folder.join(name))
}
