use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Where a clip is published.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Instagram,
    Facebook,
    /// Another page, with a login, a text and a plan of its own.
    Facebook2,
    Youtube,
    Tiktok,
}

impl Service {
    /// In the order of the page.
    pub const ALL: [Self; 5] =
        [Self::Instagram, Self::Facebook, Self::Facebook2, Self::Youtube, Self::Tiktok];

    /// As it is written in addresses, in the database and in `clip.json`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Instagram => "instagram",
            Self::Facebook => "facebook",
            Self::Facebook2 => "facebook2",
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
            Self::Facebook2 => "Facebook – druhá stránka",
            Self::Youtube => "YouTube Shorts",
            Self::Tiktok => "TikTok",
        }
    }

    /// Whether it is a page on Facebook.
    #[must_use]
    pub const fn is_facebook(self) -> bool {
        matches!(self, Self::Facebook | Self::Facebook2)
    }

    /// Whether a person is asked before a press if the clip is there already by another way. Our
    /// program may read the list of videos only there, and people also publish there by hand.
    #[must_use]
    pub const fn is_asked_for_others(self) -> bool {
        matches!(self, Self::Tiktok)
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
///   "made_with_ai": true,
///   "texts": {
///     "instagram": { "text": "…" },
///     "facebook": { "text": "…" },
///     "youtube": { "title": "…", "text": "…" },
///     "tiktok": { "text": "…" }
///   }
/// }
/// ```
///
/// `made_with_ai` is for pictures that a model has made: TikTok then says so beside the video.
///
/// The texts are the first proposal. What a person saves on the page is kept in the database, and
/// this file is never written by the server. A service that is left out begins with an empty text,
/// and the second page on Facebook with the text of the first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipFile {
    pub title: String,
    #[serde(default)]
    pub made_with_ai: bool,
    /// A person has brought it to the page, and may throw it away there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uploaded: bool,
    #[serde(default)]
    pub texts: BTreeMap<Service, Text>,
}

impl ClipFile {
    /// The text that a clip begins with on a service, if there is one.
    #[must_use]
    pub fn proposal(&self, service: Service) -> Option<&Text> {
        let of_first = || self.texts.get(&Service::Facebook);
        let own = self.texts.get(&service);
        if service == Service::Facebook2 { own.or_else(of_first) } else { own }
    }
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
    fn the_second_page_begins_with_the_text_of_the_first() {
        let read = |texts: &str| -> ClipFile {
            serde_json::from_str(&format!(r#"{{"title":"T","texts":{{{texts}}}}}"#)).unwrap()
        };
        let text = |file: &ClipFile, service| file.proposal(service).map(|t| t.text.clone());
        let first = read(r#""facebook":{"text":"prvá"}"#);
        assert_eq!(text(&first, Service::Facebook2).as_deref(), Some("prvá"));
        assert_eq!(text(&first, Service::Instagram), None);
        let both = read(r#""facebook":{"text":"prvá"},"facebook2":{"text":"druhá"}"#);
        assert_eq!(text(&both, Service::Facebook2).as_deref(), Some("druhá"));
        let second = read(r#""facebook2":{"text":"druhá"}"#);
        assert_eq!(text(&second, Service::Facebook), None);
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
