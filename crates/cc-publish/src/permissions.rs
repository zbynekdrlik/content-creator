//! What a connection may do. The owner's condition: it can neither delete a video nor change an old
//! one, so a login with more than this is not used at all.

use std::collections::BTreeSet;

use crate::proof::{Trouble, Why};

pub struct Permissions {
    /// Without these nothing can be published.
    pub needed: &'static [&'static str],
    /// These come with them and only read.
    pub harmless: &'static [&'static str],
}

/// Exactly this one: <https://developers.google.com/youtube/v3/docs/videos/insert>. `youtube` and
/// `youtube.force-ssl` can delete.
pub const YOUTUBE: Permissions =
    Permissions { needed: &["https://www.googleapis.com/auth/youtube.upload"], harmless: &[] };

/// Of the second login, which only reads: exactly these two, and neither can change anything.
/// <https://developers.google.com/youtube/analytics/reference/reports/query> wants both.
pub const YOUTUBE_READ: Permissions = Permissions {
    needed: &[
        "https://www.googleapis.com/auth/youtube.readonly",
        "https://www.googleapis.com/auth/yt-analytics.readonly",
    ],
    harmless: &[],
};

/// Of the third login, for the comments. It could also delete and change videos, and there is no
/// narrower one that lets us answer: <https://developers.google.com/youtube/v3/docs/comments/insert>.
/// The owner has allowed it for this alone on 29.12.2026 (issue 6). So a test holds the few calls
/// that `comments` makes, and this list must not get into the one of another login.
pub const YOUTUBE_COMMENTS: Permissions =
    Permissions { needed: &["https://www.googleapis.com/auth/youtube.force-ssl"], harmless: &[] };

/// <https://developers.facebook.com/docs/instagram-platform/content-publishing/>, and the two that
/// <https://developers.facebook.com/docs/permissions> names as their dependencies and that only
/// read. `public_profile` is given to every app and cannot be taken away. Not here, on purpose:
/// `instagram_manage_contents` deletes posts, `pages_read_user_content` deletes comments.
pub const INSTAGRAM: Permissions = Permissions {
    needed: &["instagram_basic", "instagram_content_publish"],
    harmless: &["pages_show_list", "pages_read_engagement", "public_profile"],
};

/// <https://developers.facebook.com/docs/video-api/guides/reels-publishing/>. `pages_manage_posts`
/// can delete too, and there is no narrower one: so Facebook is off unless the owner says so.
pub const FACEBOOK: Permissions = Permissions {
    needed: &["pages_manage_posts", "pages_read_engagement", "pages_show_list"],
    harmless: &["public_profile"],
};

/// <https://developers.tiktok.com/doc/tiktok-api-scopes>. The login asks for `user.info.basic`.
pub const TIKTOK: Permissions =
    Permissions { needed: &["video.upload"], harmless: &["user.info.basic"] };

impl Permissions {
    pub fn check(&self, granted: &BTreeSet<String>) -> Result<(), Trouble> {
        // An answer that names none is an odd answer, and says nothing about the login.
        if granted.is_empty() {
            return Err(Trouble::new(Why::Unreachable, "the answer has no permissions"));
        }
        let is_known = |one: &&String| {
            self.needed.contains(&one.as_str()) || self.harmless.contains(&one.as_str())
        };
        let more: Vec<&str> =
            granted.iter().filter(|one| !is_known(one)).map(String::as_str).collect();
        if !more.is_empty() {
            return Err(Trouble::new(Why::TooMuch, format!("too much: {}", more.join(", "))));
        }
        let missing: Vec<&str> =
            self.needed.iter().filter(|one| !granted.contains(**one)).copied().collect();
        if !missing.is_empty() {
            return Err(Trouble::new(Why::TooLittle, format!("missing: {}", missing.join(", "))));
        }
        Ok(())
    }
}

/// `a b`, `a,b` or both, as the services write them.
pub fn listed(told: &str) -> BTreeSet<String> {
    let all = told.split([' ', ',']).filter(|one| !one.is_empty());
    all.map(Into::into).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_needed_is_let_through() {
        let why = |permissions: &Permissions, granted: &str| {
            permissions.check(&listed(granted)).err().map(|trouble| trouble.why)
        };
        let upload = "https://www.googleapis.com/auth/youtube.upload";
        assert_eq!(why(&YOUTUBE, upload), None);
        for more in ["https://www.googleapis.com/auth/youtube", "openid"] {
            assert_eq!(why(&YOUTUBE, &format!("{upload} {more}")), Some(Why::TooMuch));
        }
        assert_eq!(why(&YOUTUBE, ""), Some(Why::Unreachable));
        let read = "https://www.googleapis.com/auth/youtube.readonly \
                    https://www.googleapis.com/auth/yt-analytics.readonly";
        assert_eq!(why(&YOUTUBE_READ, read), None);
        // Neither of the two logins does the work of the other.
        assert_eq!(why(&YOUTUBE_READ, &format!("{read} {upload}")), Some(Why::TooMuch));
        assert_eq!(why(&YOUTUBE, &format!("{upload} {read}")), Some(Why::TooMuch));
        for more in ["youtube", "youtube.force-ssl", "yt-analytics-monetary.readonly"] {
            let more = format!("{read} https://www.googleapis.com/auth/{more}");
            assert_eq!(why(&YOUTUBE_READ, &more), Some(Why::TooMuch));
        }
        assert_eq!(why(&YOUTUBE_READ, &read[..48]), Some(Why::TooLittle));
        let comments = "https://www.googleapis.com/auth/youtube.force-ssl";
        assert_eq!(why(&YOUTUBE_COMMENTS, comments), None);
        for more in [upload, read, "https://www.googleapis.com/auth/youtube"] {
            let more = format!("{comments} {more}");
            for permissions in [&YOUTUBE_COMMENTS, &YOUTUBE, &YOUTUBE_READ] {
                assert_eq!(why(permissions, &more), Some(Why::TooMuch));
            }
        }
        assert_eq!(why(&TIKTOK, "user.info.basic,video.upload"), None);
        assert_eq!(why(&TIKTOK, "video.upload,video.publish"), Some(Why::TooMuch));
        assert_eq!(why(&TIKTOK, "user.info.basic"), Some(Why::TooLittle));
        let instagram = "instagram_basic,instagram_content_publish";
        assert_eq!(why(&INSTAGRAM, instagram), None);
        for more in ["instagram_manage_contents", "pages_manage_posts", "pages_read_user_content"] {
            assert_eq!(why(&INSTAGRAM, &format!("{instagram},{more}")), Some(Why::TooMuch));
        }
    }
}
