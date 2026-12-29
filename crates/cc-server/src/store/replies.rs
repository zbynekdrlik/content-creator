use cc_core::talk::Replied;
use cc_core::{Service, api};
use rusqlite::{Connection, OptionalExtension as _, TransactionBehavior, params};

use super::{Store, broken};

/// One press of "Odpovedať".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// Made by the page for this press.
    pub key: String,
    pub clip: String,
    pub service: Service,
    /// The one that is answered.
    pub comment: String,
    pub who: String,
}

/// The clip, the comment, the state and the reason of a press that has come before.
type Before = (String, String, String, Option<String>);

/// Who answered which comment, and what came of it. Never what they wrote.
fn audit(db: &Connection, reply: &Reply, what: &str, id: Option<&str>) -> rusqlite::Result<()> {
    let Reply { clip, service, comment, who, .. } = reply;
    let about = match id {
        Some(id) => format!("to {comment}, as {id}"),
        None => format!("to {comment}"),
    };
    db.execute(
        "INSERT INTO audit (who, clip, service, what, title, text, answer)
         VALUES (?, ?, ?, ?, '', '', ?)",
        params![who, clip, service.key(), what, about],
    )?;
    tracing::info!(who, clip, service = service.key(), comment, what, "kept");
    Ok(())
}

impl Store {
    /// Whoever gets nothing here has to send the answer, and nobody else gets that. The same press
    /// that has come before gets what came of it.
    ///
    /// # Errors
    /// When the database is broken, or the key belongs to another answer.
    pub fn begin_reply(&self, reply: &Reply) -> Result<Option<Replied>, api::Error> {
        let Reply { key, clip, service, comment, who } = reply;
        let begin = || -> rusqlite::Result<Option<Before>> {
            let mut db = self.db();
            let step = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let added = step.execute(
                "INSERT INTO replies (key, clip, service, comment, who) VALUES (?, ?, ?, ?, ?)
                 ON CONFLICT (key) DO NOTHING",
                params![key, clip, service.key(), comment, who],
            )?;
            if added == 1 {
                audit(&step, reply, "reply: pressed", None)?;
                step.commit()?;
                return Ok(None);
            }
            step.query_row(
                "SELECT clip, comment, state, why FROM replies WHERE key = ?",
                [key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
        };
        match begin().map_err(|e| broken(&e))? {
            None => Ok(None),
            Some((of, to, ..)) if (&of, &to) != (clip, comment) => {
                tracing::error!(who, clip, "two different answers with the same key");
                Err(api::Error::Server)
            }
            Some((_, _, state, why)) => Ok(Some(match &*state {
                "sent" => Replied::Sent,
                "refused" => Replied::Refused(why.unwrap_or_default()),
                // The first press is still waiting, or nobody knows.
                _ => Replied::Unknown,
            })),
        }
    }

    /// What came of it. `id` is the one that the service has given to the answer.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn end_reply(
        &self,
        reply: &Reply,
        came: &Replied,
        id: Option<&str>,
    ) -> Result<(), api::Error> {
        let (state, what, why) = match came {
            Replied::Sent => ("sent", "reply: sent", None),
            Replied::Refused(why) => ("refused", "reply: refused", Some(why)),
            Replied::Unknown => ("unknown", "reply: unknown", None),
        };
        let end = || -> rusqlite::Result<()> {
            let mut db = self.db();
            let step = db.transaction()?;
            step.execute(
                "UPDATE replies SET state = ?, why = ? WHERE key = ?",
                params![state, why, reply.key],
            )?;
            audit(&step, reply, what, id)?;
            step.commit()
        };
        end().map_err(|e| broken(&e))
    }

    /// The comments of a clip that were answered in the last day and nobody knows whether it is out,
    /// with the time of the press in UTC.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn unclear_replies(
        &self,
        clip: &str,
        service: Service,
    ) -> Result<Vec<(String, String)>, api::Error> {
        let read = || -> rusqlite::Result<Vec<(String, String)>> {
            let db = self.db();
            // One that is just on its way is not unclear yet. After a restart nobody waits for it.
            let mut all = db.prepare_cached(
                "SELECT comment, max(at) FROM replies
                 WHERE clip = ? AND service = ? AND at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-1 day')
                   AND (state = 'unknown' OR state = 'sending'
                        AND at < strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-5 minutes'))
                 GROUP BY comment",
            )?;
            let all =
                all.query_map(params![clip, service.key()], |row| Ok((row.get(0)?, row.get(1)?)))?;
            all.collect()
        };
        read().map_err(|e| broken(&e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(key: &str) -> Reply {
        Reply {
            key: key.into(),
            clip: "klip".into(),
            service: Service::Youtube,
            comment: "Ug".into(),
            who: "Jana".into(),
        }
    }

    #[test]
    fn one_press_is_sent_once_whatever_came_of_it() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        for (key, came) in [
            ("press-one", Replied::Sent),
            ("press-two", Replied::Refused("nie".into())),
            ("press-three", Replied::Unknown),
        ] {
            let one = reply(key);
            assert_eq!(store.begin_reply(&one).unwrap(), None);
            // It comes again while the first one is on its way.
            assert_eq!(store.begin_reply(&one).unwrap(), Some(Replied::Unknown));
            store.end_reply(&one, &came, Some("Ug.new")).unwrap();
            assert_eq!(store.begin_reply(&one).unwrap(), Some(came));
        }
        // The key of one answer does not serve for another.
        let other = Reply { comment: "Ux".into(), ..reply("press-one") };
        assert!(store.begin_reply(&other).is_err());
        assert_eq!(store.unclear_replies("klip", Service::Youtube).unwrap().len(), 1);

        let lines = store.audit("klip", Service::Youtube).unwrap();
        assert_eq!(lines.len(), 6);
        assert_eq!((&*lines[1].who, &*lines[1].what), ("Jana", "reply: sent"));
        assert_eq!(lines[1].answer.as_deref(), Some("to Ug, as Ug.new"));
    }

    #[test]
    fn a_press_that_the_server_did_not_outlive_is_not_sent_again() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        store.begin_reply(&reply("press-one")).unwrap();
        drop(store);
        let store = Store::open(folder.path()).unwrap();
        assert_eq!(store.begin_reply(&reply("press-one")).unwrap(), Some(Replied::Unknown));
        let old = "UPDATE replies SET at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-1 hour')";
        store.db().execute(old, []).unwrap();
        assert_eq!(store.unclear_replies("klip", Service::Youtube).unwrap().len(), 1);
    }
}
