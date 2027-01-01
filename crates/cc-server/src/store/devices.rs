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

    /// What is new at these clips, and from now on it is told: whoever gets it here has to send it,
    /// and nobody gets it again. What is there at the first start is not new.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn news(&self, clips: &[api::Clip]) -> Result<Vec<News>, api::Error> {
        let mut db = self.db();
        let mut take = || {
            let step = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let is_first = step.execute("INSERT OR IGNORE INTO told_begun VALUES (1)", [])? == 1;
            let mut news = Vec::new();
            for clip in clips {
                let Some(now) = Told::of(clip) else { continue };
                let before: Option<String> = step
                    .prepare_cached("SELECT what FROM told WHERE clip = ?")?
                    .query_row([&clip.slug], |row| row.get(0))
                    .optional()?;
                // What an older version cannot read is not new either.
                let before = before.map(|text| {
                    serde_json::from_str(&text).unwrap_or_else(|error| {
                        tracing::error!(%error, clip = clip.slug, "what was told is not read");
                        now.clone()
                    })
                });
                if before.as_ref() == Some(&now) {
                    continue;
                }
                if !is_first {
                    news.extend(now.news(before.as_ref(), clip));
                }
                let text = serde_json::to_string(&now)
                    .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
                step.prepare_cached("INSERT OR REPLACE INTO told VALUES (?, ?)")?
                    .execute([&clip.slug, &text])?;
            }
            step.commit()?;
            Ok(news)
        };
        take().map_err(|e| broken(&e))
    }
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

    #[test]
    fn news_is_given_once_and_over_a_restart() {
        let (folder, store) = store();
        assert_eq!(store.news(&[clip("old", "a")]).unwrap(), []);
        drop(store);
        let store = Store::open(&folder.path().join("data")).unwrap();
        let clips = [clip("old", "a"), clip("new", "a")];
        let news = store.news(&clips).unwrap();
        assert_eq!(news.iter().map(|n| &*n.slug).collect::<Vec<_>>(), ["new"]);
        assert_eq!(store.news(&clips).unwrap(), []);
        assert_eq!(store.news(&[clip("old", "b")]).unwrap().len(), 1);
    }

    #[test]
    fn the_first_start_may_have_no_clips() {
        let (_folder, store) = store();
        assert_eq!(store.news(&[]).unwrap(), []);
        assert_eq!(store.news(&[clip("new", "a")]).unwrap().len(), 1);
    }
}
