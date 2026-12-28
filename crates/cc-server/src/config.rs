use std::collections::BTreeMap;
use std::path::PathBuf;

use cc_core::Service;
use cc_publish::Settings;

use crate::{Access, Door};

/// Everything is set by environment variables; they are described in the project's `CLAUDE.md`.
pub struct Config {
    pub port: u16,
    pub clips: PathBuf,
    pub data: PathBuf,
    pub page: PathBuf,
    pub accounts: Option<PathBuf>,
    /// Where each account is seen, for the person at the page.
    pub addresses: BTreeMap<Service, String>,
    pub services: Settings,
    pub door: Door,
}

impl Config {
    /// # Errors
    /// In words, when something is missing or two settings contradict each other.
    pub fn read(var: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let var = |name: &str| var(name).filter(|value| !value.is_empty());
        let home = || var("HOME").map(PathBuf::from).ok_or("HOME is not set");
        let folder = |name: &str, usual: &str| match var(name) {
            Some(folder) => Ok(PathBuf::from(folder)),
            None => home().map(|home| home.join(usual)),
        };

        let port = match var("CC_PORT") {
            Some(port) => port.parse().map_err(|_| format!("CC_PORT is no port: {port}"))?,
            None => 8960,
        };

        let door = match (var("CC_LOCAL_DEV"), var("CC_ACCESS_TEAM"), var("CC_ACCESS_AUD")) {
            (Some(name), None, None) => Door::Open(name),
            (None, Some(team), Some(audience)) => {
                if !team.starts_with("https://") {
                    return Err("CC_ACCESS_TEAM has to begin with https://".into());
                }
                Door::Access(Access::new(&team, audience).map_err(|e| e.to_string())?)
            }
            (Some(_), ..) => {
                return Err(
                    "CC_LOCAL_DEV lets everybody in, so it cannot be set with CC_ACCESS_*".into()
                );
            }
            _ => return Err("CC_ACCESS_TEAM and CC_ACCESS_AUD are needed to know who comes".into()),
        };

        let mut services = match var("CC_SERVICES_AT") {
            Some(base) => Settings::all_at(&base),
            None => Settings::real(),
        };
        if let Some(privacy) = var("CC_YOUTUBE_PRIVACY") {
            if !["public", "unlisted", "private"].contains(&&*privacy) {
                return Err(format!("CC_YOUTUBE_PRIVACY cannot be {privacy}"));
            }
            services.youtube_privacy = privacy;
        }

        let mut addresses = BTreeMap::new();
        for service in Service::ALL {
            let name = format!("CC_ADDRESS_{}", service.key().to_uppercase());
            if let Some(address) = var(&name) {
                if !address.starts_with("https://") {
                    return Err(format!("{name} has to begin with https://"));
                }
                addresses.insert(service, address);
            }
        }

        Ok(Self {
            port,
            clips: folder("CC_CLIPS", "clips")?,
            data: folder("CC_DATA", ".local/share/content-creator")?,
            page: var("CC_PAGE").map_or_else(|| "crates/cc-ui/dist".into(), PathBuf::from),
            accounts: var("CC_ACCOUNTS").map(PathBuf::from),
            addresses,
            services,
            door,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(set: &[(&str, &str)]) -> Result<Config, String> {
        Config::read(|name| match name {
            "HOME" => Some("/home/x".into()),
            _ => set.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).into()),
        })
    }

    const ACCESS: [(&str, &str); 2] =
        [("CC_ACCESS_TEAM", "https://team.example"), ("CC_ACCESS_AUD", "abc")];

    #[test]
    fn nobody_is_let_in_by_default() {
        assert!(read(&[]).is_err());
        assert!(read(&ACCESS[..1]).is_err());
        assert!(read(&[("CC_LOCAL_DEV", "")]).is_err());
        assert!(matches!(read(&ACCESS).unwrap().door, Door::Access(_)));
    }

    #[test]
    fn the_open_door_is_asked_for_by_name_and_alone() {
        assert!(
            matches!(read(&[("CC_LOCAL_DEV", "Ja")]).unwrap().door, Door::Open(name) if name == "Ja")
        );
        assert!(read(&[ACCESS[0], ACCESS[1], ("CC_LOCAL_DEV", "Ja")]).is_err());
        assert!(read(&[ACCESS[0], ("CC_LOCAL_DEV", "Ja")]).is_err());
    }

    #[test]
    fn what_is_usual() {
        let config = read(&ACCESS).unwrap();
        assert_eq!(config.clips, PathBuf::from("/home/x/clips"));
        assert_eq!(config.data, PathBuf::from("/home/x/.local/share/content-creator"));
        assert_eq!(config.accounts, None);
        assert_eq!(config.services.youtube_privacy, "public");
        assert!(config.services.youtube.starts_with("https://www.googleapis.com"));
    }

    #[test]
    fn mistakes_are_told() {
        let with = |name, value| read(&[ACCESS[0], ACCESS[1], (name, value)]);
        assert!(with("CC_PORT", "x").is_err());
        assert!(with("CC_ADDRESS_FACEBOOK", "javascript:x").is_err());
        let good = with("CC_ADDRESS_FACEBOOK", "https://example.org/x").unwrap();
        assert_eq!(good.addresses[&Service::Facebook], "https://example.org/x");
        assert!(with("CC_YOUTUBE_PRIVACY", "secret").is_err());
        assert_eq!(
            with("CC_YOUTUBE_PRIVACY", "private").unwrap().services.youtube_privacy,
            "private"
        );
        assert!(read(&[("CC_ACCESS_TEAM", "http://team.example"), ACCESS[1]]).is_err());
    }
}
