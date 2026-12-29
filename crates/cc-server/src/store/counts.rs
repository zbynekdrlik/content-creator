use cc_core::stats::Numbers;
use cc_core::{Service, api};
use rusqlite::{Row, params};

use super::{Store, broken};

/// The numbers of a video on one of our days.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Count {
    pub clip: String,
    pub service: Service,
    /// In Bratislava, as 2026-12-29.
    pub day: String,
    pub video: String,
    /// In UTC.
    pub read: String,
    /// Of the whole time since the video went out.
    pub numbers: Numbers,
    /// The last day of the service that is in the shares and minutes.
    pub until: Option<String>,
}

/// A clip that is out on a service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Out {
    pub clip: String,
    /// The title with which it went out.
    pub title: String,
    pub link: Option<String>,
}

impl Store {
    /// # Errors
    /// When the database is broken.
    pub fn out(&self, service: Service) -> Result<Vec<Out>, api::Error> {
        let read = || -> rusqlite::Result<Vec<Out>> {
            let db = self.db();
            let mut all = db.prepare_cached(
                "SELECT clip, title, link FROM posts
                 WHERE service = ? AND state = 'published' ORDER BY clip",
            )?;
            let one =
                |row: &Row| Ok(Out { clip: row.get(0)?, title: row.get(1)?, link: row.get(2)? });
            all.query_map([service.key()], one)?.collect()
        };
        read().map_err(|e| broken(&e))
    }

    /// The last numbers of a day stay. One that is missing now does not take away what was read
    /// before on the same day of the same video.
    ///
    /// # Errors
    /// When the database is broken. Then nothing is kept.
    pub fn count(&self, all: &[Count]) -> Result<(), api::Error> {
        let write = || -> rusqlite::Result<()> {
            let mut db = self.db();
            let step = db.transaction()?;
            for Count { clip, service, day, video, read, numbers, until } in all {
                let Numbers { views, likes, comments, shares, minutes } = numbers;
                step.execute(
                    "DELETE FROM counts WHERE clip = ? AND service = ? AND day = ? AND video <> ?",
                    params![clip, service.key(), day, video],
                )?;
                step.execute(
                    "INSERT INTO counts (clip, service, day, video, read, views, likes, comments,
                                         shares, minutes, until)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                     ON CONFLICT (clip, service, day) DO UPDATE SET
                         read = excluded.read,
                         views = ifnull(excluded.views, views),
                         likes = ifnull(excluded.likes, likes),
                         comments = ifnull(excluded.comments, comments),
                         shares = ifnull(excluded.shares, shares),
                         minutes = ifnull(excluded.minutes, minutes),
                         until = ifnull(excluded.until, until)",
                    params![
                        clip,
                        service.key(),
                        day,
                        video,
                        read,
                        views,
                        likes,
                        comments,
                        shares,
                        minutes,
                        until
                    ],
                )?;
            }
            step.commit()
        };
        write().map_err(|e| broken(&e))
    }

    /// The oldest first.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn counts(&self, clip: &str, service: Service) -> Result<Vec<Count>, api::Error> {
        let read = || -> rusqlite::Result<Vec<Count>> {
            let db = self.db();
            let mut all = db.prepare_cached(
                "SELECT * FROM counts WHERE clip = ? AND service = ? ORDER BY day",
            )?;
            let one = |row: &Row| {
                Ok(Count {
                    clip: row.get("clip")?,
                    service,
                    day: row.get("day")?,
                    video: row.get("video")?,
                    read: row.get("read")?,
                    numbers: Numbers {
                        views: row.get("views")?,
                        likes: row.get("likes")?,
                        comments: row.get("comments")?,
                        shares: row.get("shares")?,
                        minutes: row.get("minutes")?,
                    },
                    until: row.get("until")?,
                })
            };
            all.query_map(params![clip, service.key()], one)?.collect()
        };
        read().map_err(|e| broken(&e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(day: &str, views: Option<i64>, likes: Option<i64>) -> Count {
        Count {
            clip: "klip".into(),
            service: Service::Youtube,
            day: day.into(),
            video: "one".into(),
            read: format!("{day}T10:00:00Z"),
            numbers: Numbers { views, likes, ..Numbers::default() },
            until: None,
        }
    }

    #[test]
    fn there_is_one_line_for_a_day_and_nothing_is_made_a_zero() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        let kept = || store.counts("klip", Service::Youtube).unwrap();
        store.count(&[count("2026-12-28", Some(1), None)]).unwrap();
        store.count(&[count("2026-12-29", Some(5), Some(2))]).unwrap();
        store.count(&[count("2026-12-29", Some(7), None)]).unwrap();
        let views: Vec<_> = kept().iter().map(|c| (c.numbers.views, c.numbers.likes)).collect();
        assert_eq!(views, [(Some(1), None), (Some(7), Some(2))]);
        assert_eq!(kept()[0].numbers.shares, None);
        // Of another video nothing is mixed in.
        store
            .count(&[Count { video: "two".into(), ..count("2026-12-29", Some(1), None) }])
            .unwrap();
        assert_eq!((kept()[1].numbers.likes, &*kept()[1].video), (None, "two"));
        assert!(store.counts("klip", Service::Tiktok).unwrap().is_empty());
        assert!(store.count(&[count("29. 12.", Some(1), None)]).is_err());
    }
}
