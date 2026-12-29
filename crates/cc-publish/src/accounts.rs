use std::io::{Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use cc_core::Service;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

// None of these has `Debug`: they must not get into a log.

/// `youtube.json`, and `youtube-read.json` with other permissions
#[derive(Serialize, Deserialize)]
pub struct Google {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
}

/// `youtube-key.json`: it opens only what everybody can see.
#[derive(Deserialize)]
pub struct Key {
    pub key: String,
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
        self.read_at(service).map(|(account, _)| account)
    }

    /// The login, and when this very one was written.
    pub fn read_at<T: DeserializeOwned>(&self, service: Service) -> Option<(T, SystemTime)> {
        self.read_file(&name(service))
    }

    /// The same of a file that is not the login of a service.
    pub fn read_file<T: DeserializeOwned>(&self, name: &str) -> Option<(T, SystemTime)> {
        let read = || -> std::io::Result<(Vec<u8>, SystemTime)> {
            let folder = self.0.as_ref().ok_or(std::io::ErrorKind::NotFound)?;
            let mut open = std::fs::File::open(folder.join(name))?;
            let mut file = Vec::new();
            open.read_to_end(&mut file)?;
            Ok((file, open.metadata()?.modified()?))
        };
        let (file, written) = match read() {
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::error!(name, %error, "the login cannot be read");
                return None;
            }
        };
        match serde_json::from_slice(&file) {
            Ok(account) => Some((account, written)),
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

    pub fn folder(&self) -> Option<&Path> {
        self.0.as_deref()
    }

    /// When the login was written; another one has another time.
    pub fn written(&self, service: Service) -> Option<SystemTime> {
        self.written_file(&name(service))
    }

    pub fn written_file(&self, name: &str) -> Option<SystemTime> {
        std::fs::metadata(self.0.as_ref()?.join(name)).ok()?.modified().ok()
    }

    /// Writes a login that has come from the one of `written`, and says when. Not when somebody has
    /// connected the account anew meanwhile: that login is the one that counts.
    pub fn renew(
        &self,
        service: Service,
        written: SystemTime,
        account: &impl Serialize,
    ) -> std::io::Result<SystemTime> {
        if self.written(service) != Some(written) {
            return Err(std::io::Error::other("the account was connected anew meanwhile"));
        }
        self.keep(service, account)?;
        self.written(service).ok_or_else(|| std::io::ErrorKind::NotFound.into())
    }

    pub fn keep(&self, service: Service, account: &impl Serialize) -> std::io::Result<()> {
        self.keep_file(&name(service), account)
    }

    pub fn keep_file(&self, name: &str, account: &impl Serialize) -> std::io::Result<()> {
        let folder = self.0.as_ref().ok_or(std::io::ErrorKind::NotFound)?;
        keep(folder, name, account)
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
