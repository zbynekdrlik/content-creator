//! What a connection may do. The owner's condition: it can neither delete a video nor change an old
//! one, so a login with more than this is not used at all.

use std::collections::BTreeSet;

use crate::proof::{Trouble, Why};

pub struct Permissions {
    /// Without these nothing can be published.
    pub needed: &'static [&'static str],
    /// These may be there too.
    pub others: &'static [&'static str],
}

/// Exactly this one: <https://developers.google.com/youtube/v3/docs/videos/insert>. `youtube` and
/// `youtube.force-ssl` can delete.
pub const YOUTUBE: Permissions =
    Permissions { needed: &["https://www.googleapis.com/auth/youtube.upload"], others: &[] };

/// Of the second login, which only reads: exactly these two, and neither can change anything.
/// <https://developers.google.com/youtube/analytics/reference/reports/query> wants both.
pub const YOUTUBE_READ: Permissions = Permissions {
    needed: &[
        "https://www.googleapis.com/auth/youtube.readonly",
        "https://www.googleapis.com/auth/yt-analytics.readonly",
    ],
    others: &[],
};

/// Of the third login, for the comments. It could also delete and change videos, and there is no
/// narrower one that lets us answer: <https://developers.google.com/youtube/v3/docs/comments/insert>.
/// The owner has allowed it for this alone on 29.12.2026 (issue 6). So a test holds the few calls
/// that `comments` makes, and this list must not get into the one of another login.
pub const YOUTUBE_COMMENTS: Permissions =
    Permissions { needed: &["https://www.googleapis.com/auth/youtube.force-ssl"], others: &[] };

/// Instagram and Facebook have one login, of a system user of the church's business portfolio. The
/// owner has allowed it more than publishing on 29.12.2026 (issue 2): comments, messages and
/// statistics, because people may answer from the page later. `pages_manage_posts` can delete posts of
/// the page and `pages_manage_engagement` comments; the program calls neither, and a test holds the
/// few calls that it makes. The two `branded_content`, `shopping_tag_products` and `manage_metadata`
/// came along at Meta. Not here, on purpose: `instagram_manage_contents`, which deletes posts, ads and
/// `business_management`.
const META: &[&str] = &[
    "instagram_basic",
    "instagram_branded_content_ads_brand",
    "instagram_branded_content_brand",
    "instagram_content_publish",
    "instagram_manage_comments",
    "instagram_manage_insights",
    "instagram_manage_messages",
    "instagram_shopping_tag_products",
    "pages_manage_engagement",
    "pages_manage_metadata",
    "pages_manage_posts",
    "pages_messaging",
    "pages_read_engagement",
    "pages_read_user_content",
    "pages_show_list",
    "public_profile",
    "read_insights",
];

/// <https://developers.facebook.com/docs/instagram-platform/content-publishing/>
pub const INSTAGRAM: Permissions =
    Permissions { needed: &["instagram_basic", "instagram_content_publish"], others: META };

/// <https://developers.facebook.com/docs/video-api/guides/reels-publishing/>. Facebook is off unless
/// `CC_FACEBOOK_ENABLED=1`.
pub const FACEBOOK: Permissions = Permissions {
    needed: &["pages_manage_posts", "pages_read_engagement", "pages_show_list"],
    others: META,
};

/// What the owner's connection of TikTok at Zernio has, of 30.12.2026. None of them can delete a
/// video: "Instagram, TikTok and Snapchat do not let apps delete posts",
/// <https://docs.zernio.com/v2/posts/create-post-platform-deletion>.
pub const TIKTOK: Permissions = Permissions {
    needed: &["video.publish"],
    others: &[
        "biz.brand.insights",
        "biz.spark.auth",
        "comment.list",
        "comment.list.manage",
        "discovery.search.words",
        "message.list.manage",
        "message.list.read",
        "message.list.send",
        "user.account.type",
        "user.info.basic",
        "user.info.profile",
        "user.info.stats",
        "user.info.username",
        "user.insights",
        "video.insights",
        "video.list",
        "video.upload",
    ],
};

impl Permissions {
    pub fn check(&self, granted: &BTreeSet<String>) -> Result<(), Trouble> {
        // An answer that names none is an odd answer, and says nothing about the login.
        if granted.is_empty() {
            return Err(Trouble::new(Why::Unreachable, "the answer has no permissions"));
        }
        let is_known = |one: &&String| {
            self.needed.contains(&one.as_str()) || self.others.contains(&one.as_str())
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
        assert_eq!(why(&TIKTOK, "user.info.basic,video.publish"), None);
        assert_eq!(why(&TIKTOK, "video.publish,video.delete"), Some(Why::TooMuch));
        assert_eq!(why(&TIKTOK, "user.info.basic"), Some(Why::TooLittle));
        let all = META.join(",");
        for permissions in [&INSTAGRAM, &FACEBOOK] {
            assert_eq!(why(permissions, &all), None);
            for more in ["instagram_manage_contents", "ads_management", "business_management"] {
                assert_eq!(why(permissions, &format!("{all},{more}")), Some(Why::TooMuch));
            }
        }
        assert_eq!(why(&INSTAGRAM, "instagram_basic,instagram_content_publish"), None);
        assert_eq!(why(&INSTAGRAM, "instagram_basic,pages_show_list"), Some(Why::TooLittle));
        assert_eq!(why(&FACEBOOK, "pages_show_list,pages_read_engagement"), Some(Why::TooLittle));
    }
}
