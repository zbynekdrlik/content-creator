use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Where a clip is published.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Instagram,
    Facebook,
    Youtube,
    Tiktok,
}

impl Service {
    /// In the order of the page.
    pub const ALL: [Self; 4] = [Self::Instagram, Self::Facebook, Self::Youtube, Self::Tiktok];

    /// As it is written in addresses, in the database and in `clip.json`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Instagram => "instagram",
            Self::Facebook => "facebook",
            Self::Youtube => "youtube",
            Self::Tiktok => "tiktok",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|service| service.key() == key)
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Instagram => "Instagram",
            Self::Facebook => "Facebook",
            Self::Youtube => "YouTube Shorts",
            Self::Tiktok => "TikTok",
        }
    }

    /// Only YouTube has a title beside the text.
    #[must_use]
    pub const fn has_title(self) -> bool {
        matches!(self, Self::Youtube)
    }
}

/// What goes out with a clip on one service.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Text {
    /// Empty where the service has no title.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub text: String,
}

/// `clip.json`, which lies beside `clip.mp4` in the folder of a clip:
///
/// ```json
/// {
///   "title": "Name of the clip on our page",
///   "texts": {
///     "instagram": { "text": "…" },
///     "facebook": { "text": "…" },
///     "youtube": { "title": "…", "text": "…" },
///     "tiktok": { "text": "…" }
///   }
/// }
/// ```
///
/// The texts are the first proposal. What a person saves on the page is kept in the database, and
/// this file is never written by the server. A service that is left out begins with an empty text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipFile {
    pub title: String,
    #[serde(default)]
    pub texts: BTreeMap<Service, Text>,
}

/// What an account is called, from the end of its address: "https://example.org/@name" is "@name".
#[must_use]
pub fn account_name(address: &str) -> &str {
    let address = address.trim_end_matches('/');
    address.rsplit('/').next().unwrap_or(address)
}

/// Whether the name of a folder may be a clip: it goes into addresses and paths as it is.
#[must_use]
pub fn is_slug(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_file_is_read() {
        let file: ClipFile = serde_json::from_str(
            r##"{"title":"Názov","texts":{"youtube":{"title":"T","text":"P"},"tiktok":{"text":"#a"}}}"##,
        )
        .unwrap();
        assert_eq!(file.title, "Názov");
        assert_eq!(file.texts[&Service::Youtube].title, "T");
        assert_eq!(file.texts[&Service::Tiktok], Text { title: String::new(), text: "#a".into() });
        assert!(!file.texts.contains_key(&Service::Instagram));
    }

    #[test]
    fn a_service_that_we_do_not_know_is_a_mistake_in_the_file() {
        let file = r#"{"title":"T","texts":{"instagran":{"text":"x"}}}"#;
        assert!(serde_json::from_str::<ClipFile>(file).is_err());
    }

    #[test]
    fn keys_go_there_and_back() {
        for service in Service::ALL {
            assert_eq!(Service::from_key(service.key()), Some(service));
            assert_eq!(serde_json::to_value(service).unwrap(), service.key());
        }
        assert_eq!(Service::from_key("friendica"), None);
    }

    #[test]
    fn an_account_is_called_by_the_end_of_its_address() {
        assert_eq!(account_name("https://example.org/@name"), "@name");
        assert_eq!(account_name("https://example.org/name/"), "name");
    }

    #[test]
    fn a_slug_cannot_leave_the_folder() {
        assert!(is_slug("preco-sa-2"));
        assert!(is_slug(&"a".repeat(100)));
        for bad in ["", "..", ".", "a/b", "a\\b", "A", "a b", "č", &"a".repeat(101)] {
            assert!(!is_slug(bad), "{bad}");
        }
    }
}
