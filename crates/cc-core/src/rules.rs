//! What each service takes. Read on 28.12.2026:
//! - Instagram, "Maximum 2200 characters, 30 hashtags, and 20 @ tags":
//!   <https://developers.facebook.com/docs/instagram-platform/instagram-graph-api/reference/ig-user/media>
//! - Facebook gives no limit for the description of a reel, so there is none here:
//!   <https://developers.facebook.com/docs/video-api/guides/reels-publishing/>
//! - YouTube, a title of 100 characters, a description of 5000, neither with `<` or `>`:
//!   <https://developers.google.com/youtube/v3/docs/videos>
//! - TikTok, 2200 UTF-16 units. This is the limit of a caption of a direct post; a draft takes no
//!   caption at all, but the person pastes this text into the same field in the app:
//!   <https://developers.tiktok.com/doc/content-posting-api-reference-direct-post>

use crate::{Service, Text};

/// Something that has a limit, as the page shows it below the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Count {
    pub what: &'static str,
    pub is: usize,
    pub most: usize,
}

impl Count {
    #[must_use]
    pub const fn is_over(&self) -> bool {
        self.is > self.most
    }
}

/// Why a text cannot be published as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    NoTitle,
    NoText,
    Over(Count),
    Brackets,
}

impl Problem {
    /// For the person at the page.
    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::NoTitle => "Chýba názov.".into(),
            Self::NoText => "Chýba popis.".into(),
            Self::Over(count) => {
                format!("{}: {}, povolených je najviac {}.", count.what, count.is, count.most)
            }
            Self::Brackets => "YouTube nepovoľuje znaky < a >.".into(),
        }
    }
}

/// How many words begin with `mark` and go on, as `#viera` does.
fn marked(text: &str, mark: char) -> usize {
    let mut before = None;
    let mut found = 0;
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        let begins = before.is_none_or(|b: char| !b.is_alphanumeric());
        let goes_on = letters.peek().is_some_and(|n| n.is_alphanumeric() || *n == '_');
        if letter == mark && begins && goes_on {
            found += 1;
        }
        before = Some(letter);
    }
    found
}

#[must_use]
pub fn counts(service: Service, text: &Text) -> Vec<Count> {
    let letters = text.text.chars().count();
    match service {
        Service::Instagram => vec![
            Count { what: "Znaky", is: letters, most: 2200 },
            Count { what: "Hashtagy", is: marked(&text.text, '#'), most: 30 },
            Count { what: "Označenia @", is: marked(&text.text, '@'), most: 20 },
        ],
        Service::Facebook | Service::Facebook2 => Vec::new(),
        Service::Youtube => vec![
            Count { what: "Znaky v názve", is: text.title.chars().count(), most: 100 },
            Count { what: "Znaky v popise", is: letters, most: 5000 },
        ],
        Service::Tiktok => {
            vec![Count { what: "Znaky", is: text.text.encode_utf16().count(), most: 2200 }]
        }
    }
}

/// Nothing is published while there is one. A draft with problems can be saved.
#[must_use]
pub fn problems(service: Service, text: &Text) -> Vec<Problem> {
    let mut found = Vec::new();
    if service.has_title() && text.title.trim().is_empty() {
        found.push(Problem::NoTitle);
    }
    if text.text.trim().is_empty() {
        found.push(Problem::NoText);
    }
    found.extend(counts(service, text).into_iter().filter(Count::is_over).map(Problem::Over));
    let both = [&text.title, &text.text];
    if service == Service::Youtube && both.iter().any(|t| t.contains(['<', '>'])) {
        found.push(Problem::Brackets);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Text {
        Text { title: "Názov".into(), text: text.into() }
    }

    #[test]
    fn a_usual_text_is_all_right_everywhere() {
        for service in Service::ALL {
            assert_eq!(problems(service, &text("Kam sa pozeráš? 🚗 #viera")), []);
        }
    }

    #[test]
    fn the_last_letter_that_fits() {
        for (service, most) in
            [(Service::Instagram, 2200), (Service::Youtube, 5000), (Service::Tiktok, 2200)]
        {
            assert_eq!(problems(service, &text(&"č".repeat(most))), []);
            let over = problems(service, &text(&"č".repeat(most + 1)));
            assert!(matches!(over[..], [Problem::Over(Count { is, .. })] if is == most + 1));
        }
    }

    #[test]
    fn tiktok_counts_a_picture_as_two() {
        assert_eq!(counts(Service::Tiktok, &text("🚗"))[0].is, 2);
        assert_eq!(counts(Service::Instagram, &text("🚗"))[0].is, 1);
    }

    #[test]
    fn hashtags_and_people_are_counted() {
        assert_eq!(marked("#a #b\n#č, x#y # ## #_z", '#'), 4);
        assert_eq!(marked("meno@example.org @niekto", '@'), 1);
        assert_eq!(problems(Service::Instagram, &text(&"#a ".repeat(30))), []);
        assert_eq!(problems(Service::Instagram, &text(&"#a ".repeat(31))).len(), 1);
        assert_eq!(problems(Service::Instagram, &text(&"@a ".repeat(21))).len(), 1);
    }

    #[test]
    fn youtube_wants_a_title_without_brackets() {
        let mut one = text("x");
        one.title = " ".into();
        assert_eq!(problems(Service::Youtube, &one), [Problem::NoTitle]);
        assert_eq!(problems(Service::Instagram, &one), []);
        one.title = "a > b".into();
        assert_eq!(problems(Service::Youtube, &one), [Problem::Brackets]);
        one.title = "a".repeat(101);
        assert_eq!(problems(Service::Youtube, &one).len(), 1);
    }

    #[test]
    fn an_empty_text_is_not_published() {
        assert_eq!(problems(Service::Tiktok, &text("\n ")), [Problem::NoText]);
    }

    #[test]
    fn words_are_for_a_person() {
        let over = Problem::Over(Count { what: "Hashtagy", is: 31, most: 30 });
        assert_eq!(over.words(), "Hashtagy: 31, povolených je najviac 30.");
    }
}
