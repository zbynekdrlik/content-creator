use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use cc_core::Service;
use cc_publish::Settings;

use crate::{Access, Clock, Door};

/// A service may work on a video for a while before it can be seen.
const LOOK_AFTER: Duration = Duration::from_mins(30);

/// Everything is set by environment variables; they are described in the project's `CLAUDE.md`.
pub struct Config {
    pub port: u16,
    pub clips: PathBuf,
    pub data: PathBuf,
    pub page: PathBuf,
    pub accounts: Option<PathBuf>,
    /// Where each account is seen, for the person at the page.
    pub addresses: BTreeMap<Service, String>,
    /// Where people open the page, without a slash at the end. Google sends them back there.
    pub address: Option<String>,
    pub services: Settings,
    /// The stand-in for the services, which then is the one for the phones too.
    pub stand_in: Option<String>,
    pub door: Door,
    /// How long after an unknown result somebody can say that the video is not there.
    pub look_after: Duration,
    /// By which plans go out.
    pub clock: Clock,
    /// How often something can go out to one service in a day, when it is not as usual.
    pub most_a_day: Option<u32>,
    /// The arguments of ffmpeg for a video that a person brings.
    pub encoder: Vec<String>,
}

/// The folder that is set by `name`, or the `usual` one in the home.
fn folder(
    var: impl Fn(&str) -> Option<String>,
    name: &str,
    usual: &str,
) -> Result<PathBuf, String> {
    let set = |name: &str| var(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    match set(name) {
        Some(folder) => Ok(folder),
        None => Ok(set("HOME").ok_or("HOME is not set")?.join(usual)),
    }
}

/// The address of the page: a whole host, because the address that Google knows is made from it.
/// The one of a browser test is on this computer.
fn public_address(address: &str, is_test: bool) -> Result<String, String> {
    let is_right = |url: &reqwest::Url| {
        let is_here = is_test && url.scheme() == "http" && url.host_str() == Some("127.0.0.1");
        let is_whole = url.path() == "/" && url.query().is_none() && url.fragment().is_none();
        (url.scheme() == "https" || is_here)
            && is_whole
            && url.username().is_empty()
            && url.password().is_none()
    };
    match reqwest::Url::parse(address) {
        Ok(url) if is_right(&url) => Ok(url.as_str().trim_end_matches('/').into()),
        _ => Err("CC_ADDRESS has to be https://<host> and nothing more".into()),
    }
}

impl Config {
    /// # Errors
    /// In words, when something is missing or two settings contradict each other.
    pub fn read(var: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let var = |name: &str| var(name).filter(|value| !value.is_empty());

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

        let mut services = Self::services(var)?;
        let stand_in = var("CC_SERVICES_AT");
        let accounts = var("CC_ACCOUNTS").map(PathBuf::from);
        if matches!(door, Door::Open(_)) && accounts.is_some() && stand_in.is_none() {
            return Err(
                "CC_LOCAL_DEV lets everybody in, so it cannot be used with CC_ACCOUNTS and \
                        the real services"
                    .into(),
            );
        }
        let look_after = match var("CC_LOOK_AFTER_SECONDS") {
            None => LOOK_AFTER,
            Some(_) if stand_in.is_none() => {
                return Err("CC_LOOK_AFTER_SECONDS is only for tests with CC_SERVICES_AT".into());
            }
            Some(seconds) => {
                let seconds = seconds.parse().map_err(|_| "CC_LOOK_AFTER_SECONDS is no number")?;
                Duration::from_secs(seconds)
            }
        };
        let clock = match var("CC_CLOCK_AHEAD") {
            None => Clock::default(),
            Some(_) if stand_in.is_none() => {
                return Err("CC_CLOCK_AHEAD is only for tests with CC_SERVICES_AT".into());
            }
            Some(file) => Clock::ahead_by(file.into()),
        };
        let most_a_day = match var("CC_MOST_A_DAY") {
            None => None,
            Some(_) if stand_in.is_none() => {
                return Err("CC_MOST_A_DAY is only for tests with CC_SERVICES_AT".into());
            }
            Some(most) => Some(most.parse().map_err(|_| "CC_MOST_A_DAY is no number")?),
        };
        let encoder = match var("CC_ENCODER") {
            None => crate::usual_encoder(),
            Some(_) if stand_in.is_none() => {
                return Err("CC_ENCODER is only for tests with CC_SERVICES_AT".into());
            }
            Some(words) => words.split_whitespace().map(Into::into).collect(),
        };
        if let Some(privacy) = var("CC_YOUTUBE_PRIVACY") {
            if !["public", "unlisted", "private"].contains(&&*privacy) {
                return Err(format!("CC_YOUTUBE_PRIVACY cannot be {privacy}"));
            }
            services.youtube_privacy = privacy;
        }

        if let Some(share) = var("CC_SHARE") {
            if stand_in.is_some() {
                return Err("CC_SHARE cannot be used with CC_SERVICES_AT".into());
            }
            services.share = share.split_whitespace().map(Into::into).collect();
        }

        let address = var("CC_ADDRESS")
            .map(|address| public_address(&address, stand_in.is_some()))
            .transpose()?;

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
            clips: folder(var, "CC_CLIPS", "clips")?,
            data: Self::data(var)?,
            page: var("CC_PAGE").map_or_else(|| "crates/cc-ui/dist".into(), PathBuf::from),
            accounts,
            addresses,
            address,
            services,
            stand_in,
            door,
            look_after,
            clock,
            most_a_day,
            encoder,
        })
    }

    /// Where the data are; also for the command that asks about the notes.
    ///
    /// # Errors
    /// When there is no home either.
    pub fn data(var: impl Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
        folder(var, "CC_DATA", ".local/share/content-creator")
    }

    /// Which services, and at what addresses; also for the command that connects an account.
    ///
    /// # Errors
    /// When the stand-in is not on this computer.
    pub fn services(var: impl Fn(&str) -> Option<String>) -> Result<Settings, String> {
        let mut settings = match var("CC_SERVICES_AT").filter(|base| !base.is_empty()) {
            // Logins are sent there.
            Some(base) if !base.starts_with("http://127.0.0.1:") => {
                return Err("CC_SERVICES_AT has to begin with http://127.0.0.1:".into());
            }
            Some(base) => Settings::all_at(&base),
            None => Settings::real(),
        };
        settings.is_facebook_on = match var("CC_FACEBOOK_ENABLED").as_deref() {
            Some("1") => true,
            None | Some("" | "0") => false,
            Some(other) => return Err(format!("CC_FACEBOOK_ENABLED is 1 or 0, not {other}")),
        };
        Ok(settings)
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
    fn a_test_shares_nothing_with_the_world() {
        let share = ("CC_SHARE", "share --public");
        let real = read(&[ACCESS[0], ACCESS[1], share]).unwrap();
        assert_eq!(real.services.share, ["share", "--public"]);
        let at = ("CC_SERVICES_AT", "http://127.0.0.1:9");
        assert!(read(&[ACCESS[0], ACCESS[1], share, at]).is_err());
    }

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
    fn the_open_door_and_real_accounts_do_not_go_together() {
        let dev = ("CC_LOCAL_DEV", "Ja");
        let accounts = ("CC_ACCOUNTS", "/x");
        assert!(read(&[dev, accounts]).is_err());
        assert!(read(&[dev, accounts, ("CC_SERVICES_AT", "http://127.0.0.1:1")]).is_ok());
        assert!(read(&[dev, accounts, ("CC_SERVICES_AT", "https://example.org")]).is_err());
        assert!(read(&[ACCESS[0], ACCESS[1], accounts]).is_ok());
    }

    #[test]
    fn facebook_is_off_until_it_is_switched_on() {
        let with = |value| read(&[ACCESS[0], ACCESS[1], ("CC_FACEBOOK_ENABLED", value)]);
        assert!(!read(&ACCESS).unwrap().services.is_facebook_on);
        assert!(!with("0").unwrap().services.is_facebook_on);
        assert!(with("1").unwrap().services.is_facebook_on);
        assert!(with("yes").is_err());
    }

    #[test]
    fn the_time_to_look_is_shorter_only_for_tests() {
        assert_eq!(read(&ACCESS).unwrap().look_after, Duration::from_mins(30));
        let short = ("CC_LOOK_AFTER_SECONDS", "3");
        assert!(read(&[ACCESS[0], ACCESS[1], short]).is_err());
        let short = [ACCESS[0], ACCESS[1], short, ("CC_SERVICES_AT", "http://127.0.0.1:1")];
        assert_eq!(read(&short).unwrap().look_after, Duration::from_secs(3));
    }

    #[test]
    fn the_clock_is_another_one_only_for_tests() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let ahead = ("CC_CLOCK_AHEAD", file.path().to_str().unwrap());
        assert!(read(&[ACCESS[0], ACCESS[1], ahead]).is_err());
        let test = [ACCESS[0], ACCESS[1], ahead, ("CC_SERVICES_AT", "http://127.0.0.1:1")];
        let clock = read(&test).unwrap().clock;
        let ahead = || clock.now().duration_since(jiff::Timestamp::now()).as_secs();
        assert_eq!(ahead(), 0);
        std::fs::write(file.path(), "3600\n").unwrap();
        assert!((3599..=3600).contains(&ahead()));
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
    fn the_address_of_the_page_is_a_whole_host() {
        let with = |address, more: &[_]| {
            read(&[&[ACCESS[0], ACCESS[1], ("CC_ADDRESS", address)], more].concat())
        };
        let good = |address| with(address, &[]).unwrap().address;
        assert_eq!(read(&ACCESS).unwrap().address, None);
        assert_eq!(good("https://klipy.example").as_deref(), Some("https://klipy.example"));
        assert_eq!(good("https://klipy.example/").as_deref(), Some("https://klipy.example"));
        for bad in [
            "klipy.example",
            "http://klipy.example",
            "http://127.0.0.1:1",
            "https://klipy.example/x",
            "https://klipy.example?x",
            "https://klipy.example/#x",
            "https://a@klipy.example",
            "javascript:x",
        ] {
            assert!(with(bad, &[]).is_err(), "{bad}");
        }
        let test = [("CC_SERVICES_AT", "http://127.0.0.1:1")];
        assert!(with("http://127.0.0.1:2", &test).is_ok());
        assert!(with("http://klipy.example", &test).is_err());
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
