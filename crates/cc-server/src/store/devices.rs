use cc_core::api;
use cc_core::news::{News, Told};
use rusqlite::{OptionalExtension as _, TransactionBehavior, params};

use super::{Store, broken};

/// More devices than this nobody here has, so it is a fault.
const MOST: i64 = 100;

/// A browser that gets notifications.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub address: String,
    pub key: String,
    pub secret: String,
}

impl Store {
    /// # Errors
    /// When the database is broken or there are too many.
    pub fn add_device(&self, who: &str, device: &Device) -> Result<(), api::Error> {
        let Device { address, key, secret } = device;
        let added = self.db().execute(
            "INSERT INTO devices (address, key, secret, who)
             SELECT ?1, ?2, ?3, ?4
             WHERE (SELECT count(*) FROM devices WHERE address <> ?1) < ?5
             ON CONFLICT (address) DO UPDATE SET key = ?2, secret = ?3, who = ?4",
            params![address, key, secret, who, MOST],
        );
        if added.map_err(|e| broken(&e))? == 0 {
            tracing::error!(who, "too many devices");
            return Err(api::Error::Server);
        }
        tracing::info!(who, "a device gets notifications");
        Ok(())
    }

    /// Says whether it was there.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn remove_device(&self, address: &str) -> Result<bool, api::Error> {
        let gone = self.db().execute("DELETE FROM devices WHERE address = ?", [address]);
        Ok(gone.map_err(|e| broken(&e))? > 0)
    }

    /// # Errors
    /// When the database is broken.
    pub fn devices(&self) -> Result<Vec<Device>, api::Error> {
        let read = || {
            self.db()
                .prepare_cached("SELECT address, key, secret FROM devices ORDER BY since, address")?
                .query_map([], |row| {
                    Ok(Device { address: row.get(0)?, key: row.get(1)?, secret: row.get(2)? })
                })?
                .collect::<rusqlite::Result<_>>()
        };
        read().map_err(|e| broken(&e))
    }

    /// Writes down what is new at these clips, for [`Self::waiting_news`]. What is there at the first
    /// look is not new.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn look_for_news(&self, clips: &[api::Clip]) -> Result<(), api::Error> {
        let mut db = self.db();
        let mut look = || {
            let step = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let is_first = step.execute("INSERT OR IGNORE INTO told_begun VALUES (1)", [])? == 1;
            for clip in clips {
                let text: Option<String> = step
                    .prepare_cached("SELECT what FROM told WHERE clip = ?")?
                    .query_row([&clip.slug], |row| row.get(0))
                    .optional()?;
                let read = text.as_deref().map(serde_json::from_str::<Told>);
                let (before, is_readable) = match read {
                    None => (None, true),
                    Some(Ok(before)) => (Some(before), true),
                    Some(Err(error)) => {
                        tracing::error!(%error, clip = clip.slug, "what was told is not read");
                        (None, false)
                    }
                };
                let Some((now, news)) = Told::next(before.as_ref(), clip) else { continue };
                if before.as_ref() == Some(&now) {
                    continue;
                }
                // Of a clip whose line cannot be read nobody knows what is new: it begins again.
                if !is_first && is_readable {
                    for one in &news {
                        step.prepare_cached("INSERT INTO news (what, at) VALUES (?, ?)")?
                            .execute(params![text_of(one)?, super::now()])?;
                    }
                }
                step.prepare_cached("INSERT OR REPLACE INTO told VALUES (?, ?)")?
                    .execute([&clip.slug, &text_of(&now)?])?;
            }
            step.commit()
        };
        look().map_err(|e| broken(&e))
    }

    /// The oldest first, each with its number and its Unix time.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn waiting_news(&self) -> Result<Vec<(i64, i64, News)>, api::Error> {
        let read = || {
            self.db()
                .prepare_cached("SELECT id, at, what FROM news ORDER BY id")?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<rusqlite::Result<Vec<(i64, i64, String)>>>()
        };
        let mut news = Vec::new();
        for (id, at, text) in read().map_err(|e| broken(&e))? {
            match serde_json::from_str(&text) {
                Ok(one) => news.push((id, at, one)),
                // Of an older version. It must not hold up the others.
                Err(error) => {
                    tracing::error!(%error, id, "a notification cannot be read");
                    self.end_news(id)?;
                }
            }
        }
        Ok(news)
    }

    /// It was sent, or is not worth it any more.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn end_news(&self, id: i64) -> Result<(), api::Error> {
        let ended = self.db().execute("DELETE FROM news WHERE id = ?", [id]);
        ended.map(|_| ()).map_err(|e| broken(&e))
    }
}

fn text_of(what: &impl serde::Serialize) -> rusqlite::Result<String> {
    serde_json::to_string(what)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("data")).unwrap();
        (folder, store)
    }

    fn device(address: &str, key: &str) -> Device {
        Device { address: address.into(), key: key.into(), secret: "s".into() }
    }

    fn clip(slug: &str, fingerprint: &str) -> api::Clip {
        api::Clip {
            slug: slug.into(),
            title: slug.into(),
            fingerprint: Some(fingerprint.into()),
            is_broken: false,
            can_discard: false,
            is_gone: false,
            posts: vec![],
            notes: vec![],
        }
    }

    #[test]
    fn a_browser_is_one_device() {
        let (_folder, store) = store();
        store.add_device("a", &device("x", "1")).unwrap();
        store.add_device("b", &device("x", "2")).unwrap();
        store.add_device("b", &device("y", "3")).unwrap();
        assert_eq!(store.devices().unwrap(), [device("x", "2"), device("y", "3")]);
        assert!(store.remove_device("x").unwrap());
        assert!(!store.remove_device("x").unwrap());
        assert_eq!(store.devices().unwrap(), [device("y", "3")]);
    }

    #[test]
    fn there_is_an_end_to_devices() {
        let (_folder, store) = store();
        for number in 0..MOST {
            store.add_device("a", &device(&number.to_string(), "1")).unwrap();
        }
        assert_eq!(store.add_device("a", &device("over", "1")), Err(api::Error::Server));
        store.add_device("a", &device("0", "2")).unwrap();
    }

    /// What is new at these clips, as it is sent.
    fn sent(store: &Store, clips: &[api::Clip]) -> Vec<String> {
        store.look_for_news(clips).unwrap();
        let waiting = store.waiting_news().unwrap();
        for (id, ..) in &waiting {
            store.end_news(*id).unwrap();
        }
        waiting.into_iter().map(|(_, _, news)| news.slug).collect()
    }

    #[test]
    fn news_is_told_once_and_over_a_restart() {
        let (folder, store) = store();
        assert_eq!(sent(&store, &[clip("old", "a")]), [""; 0]);
        let clips = [clip("old", "a"), clip("new", "a")];
        store.look_for_news(&clips).unwrap();
        drop(store);
        // The one before has ended before it could send.
        let store = Store::open(&folder.path().join("data")).unwrap();
        store.db().execute("INSERT INTO news (what, at) VALUES ('x', 1)", []).unwrap();
        assert_eq!(sent(&store, &clips), ["new"]);
        assert_eq!(sent(&store, &clips), [""; 0]);
        assert_eq!(sent(&store, &[clip("old", "b")]), ["old"]);
    }

    #[test]
    fn the_first_start_may_have_no_clips() {
        let (_folder, store) = store();
        assert_eq!(sent(&store, &[]), [""; 0]);
        assert_eq!(sent(&store, &[clip("new", "a")]), ["new"]);
    }

    #[test]
    fn a_line_that_cannot_be_read_does_not_silence_its_clip() {
        let (_folder, store) = store();
        assert_eq!(sent(&store, &[clip("old", "a")]), [""; 0]);
        store.db().execute("UPDATE told SET what = 'x'", []).unwrap();
        assert_eq!(sent(&store, &[clip("old", "b")]), [""; 0]);
        assert_eq!(sent(&store, &[clip("old", "c")]), ["old"]);
    }
}
