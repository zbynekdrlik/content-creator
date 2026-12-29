use std::time::Duration;

use cc_core::talk::{Open, Replied, SENDING, TOO_EARLY};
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

/// What to do with a press.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Begun {
    /// Whoever gets this has to send the answer, and nobody else gets it.
    Go,
    /// The same press has come before, and this came of it.
    Before(Replied),
    /// Another answer to this comment may be out.
    Other { is_sending: bool },
}

/// What came of a press. Nothing when there was none with this key.
fn came(db: &Connection, clip: &str, key: &str) -> rusqlite::Result<Option<Replied>> {
    let row = db.query_row(
        "SELECT state, why FROM replies WHERE clip = ? AND key = ?",
        [clip, key],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
    );
    let came = |(state, why): (String, Option<String>)| match &*state {
        "sending" => Replied::Sending,
        "sent" => Replied::Sent,
        "refused" => Replied::Refused(why.unwrap_or_default()),
        _ => Replied::Unknown,
    };
    Ok(row.optional()?.map(came))
}

/// How long after the press nobody can say yet that the answer is not there, at `now` in Unix time. A
/// clock that was set back makes it longer.
fn wait(pressed: i64, now: i64, after: Duration) -> u32 {
    let until = pressed.saturating_add_unsigned(after.as_secs());
    u32::try_from(until.saturating_sub(now).max(0)).unwrap_or(u32::MAX)
}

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
    /// Decides in one step whether this press sends its answer.
    ///
    /// # Errors
    /// When the database is broken, or the key belongs to another answer.
    pub fn begin_reply(&self, reply: &Reply) -> Result<Begun, api::Error> {
        let Reply { key, clip, service, comment, who } = reply;
        let begin = || -> rusqlite::Result<Option<Begun>> {
            let mut db = self.db();
            let step = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let before = step.query_row(
                "SELECT clip = ? AND comment = ? FROM replies WHERE key = ?",
                [clip, comment, key],
                |row| row.get::<_, bool>(0),
            );
            match before.optional()? {
                Some(true) => return Ok(came(&step, clip, key)?.map(Begun::Before)),
                Some(false) => return Ok(None),
                None => {}
            }
            // As the index `one_open_reply`, which would refuse the row.
            let open = step.query_row(
                "SELECT state = 'sending' FROM replies WHERE service = ? AND comment = ?
                 AND (state = 'sending' OR (state = 'unknown' AND decided IS NULL))",
                [service.key(), comment],
                |row| row.get(0),
            );
            if let Some(is_sending) = open.optional()? {
                return Ok(Some(Begun::Other { is_sending }));
            }
            step.execute(
                "INSERT INTO replies (key, clip, service, comment, who) VALUES (?, ?, ?, ?, ?)",
                params![key, clip, service.key(), comment, who],
            )?;
            audit(&step, reply, "reply: pressed", None)?;
            step.commit()?;
            Ok(Some(Begun::Go))
        };
        begin().map_err(|e| broken(&e))?.ok_or_else(|| {
            tracing::error!(who, clip, "two different answers with the same key");
            api::Error::Server
        })
    }

    /// # Errors
    /// When the database is broken.
    pub fn reply(&self, clip: &str, key: &str) -> Result<Option<Replied>, api::Error> {
        came(&self.db(), clip, key).map_err(|e| broken(&e))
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
            // An end is never "sending". If it were, nobody would know.
            Replied::Unknown | Replied::Sending => ("unknown", "reply: unknown", None),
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

    /// A person has looked whether an answer is there. The first word counts. That it is not there can
    /// be said only `after` some time from the press: the service may take it in when we have stopped
    /// waiting. `now` is in Unix time.
    ///
    /// # Errors
    /// When it is still on its way, it is too early, its end is known, or somebody has said the
    /// opposite.
    pub fn decide_reply(
        &self,
        clip: &str,
        key: &str,
        who: &str,
        is_there: bool,
        (now, after): (i64, Duration),
    ) -> Result<(), api::Error> {
        let decided = if is_there { "there" } else { "not there" };
        let decide = || -> rusqlite::Result<Result<(), api::Error>> {
            let mut db = self.db();
            let step = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let row = step.query_row(
                "SELECT state, decided, comment, service, CAST(strftime('%s', at) AS INTEGER)
                 FROM replies WHERE clip = ? AND key = ?",
                [clip, key],
                |row| {
                    let before: Option<String> = row.get(1)?;
                    let (state, comment): (String, String) = (row.get(0)?, row.get(2)?);
                    Ok((state, before, comment, row.get::<_, String>(3)?, row.get(4)?))
                },
            );
            let Some((state, before, comment, service, pressed)) = row.optional()? else {
                return Ok(Err(api::Error::NotFound));
            };
            if state == "sending" {
                return Ok(Err(api::Error::Text(SENDING.into())));
            }
            if before.as_deref() == Some(decided) {
                return Ok(Ok(()));
            }
            let service = Service::from_key(&service).filter(|_| state == "unknown");
            let (None, Some(service)) = (before, service) else {
                let words = "Medzitým sa to zmenilo. Načítajte stránku znova.";
                return Ok(Err(api::Error::Text(words.into())));
            };
            if !is_there && wait(pressed, now, after) > 0 {
                return Ok(Err(api::Error::Text(TOO_EARLY.into())));
            }
            step.execute("UPDATE replies SET decided = ? WHERE key = ?", [decided, key])?;
            let (key, clip, who) = (key.into(), clip.into(), who.into());
            let reply = Reply { key, clip, service, comment, who };
            audit(&step, &reply, &format!("reply: is {decided}"), None)?;
            step.commit()?;
            Ok(Ok(()))
        };
        decide().map_err(|e| broken(&e))?
    }

    /// The answers of a clip whose end is not known, each with its comment. They stay until a person
    /// has decided.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn open_replies(
        &self,
        clip: &str,
        service: Service,
        (now, after): (i64, Duration),
    ) -> Result<Vec<(String, Open)>, api::Error> {
        let read = || -> rusqlite::Result<Vec<(String, Open)>> {
            let db = self.db();
            let mut all = db.prepare_cached(
                "SELECT comment, key, at, state = 'sending', CAST(strftime('%s', at) AS INTEGER)
                 FROM replies
                 WHERE clip = ? AND service = ?
                   AND (state = 'sending' OR (state = 'unknown' AND decided IS NULL))",
            )?;
            let all = all.query_map(params![clip, service.key()], |row| {
                let wait = wait(row.get(4)?, now, after);
                let (key, when, is_sending) = (row.get(1)?, row.get(2)?, row.get(3)?);
                let open = Open { key, when, is_sending, wait };
                Ok((row.get(0)?, open))
            })?;
            all.collect()
        };
        read().map_err(|e| broken(&e))
    }

    /// At the start of the server: of what was on its way when the last one ended nobody knows the
    /// end. This one alone holds the data, so nobody is still sending.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn recover_replies(&self) -> Result<(), api::Error> {
        let recover = || -> rusqlite::Result<()> {
            let mut db = self.db();
            let step = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            step.execute(
                "INSERT INTO audit (who, clip, service, what, title, text, answer)
                 SELECT 'server', clip, service, 'reply: unknown', '', '', 'to ' || comment
                 FROM replies WHERE state = 'sending'",
                [],
            )?;
            step.execute("UPDATE replies SET state = 'unknown' WHERE state = 'sending'", [])?;
            step.commit()
        };
        recover().map_err(|e| broken(&e))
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
            assert_eq!(store.begin_reply(&one).unwrap(), Begun::Go);
            // It comes again while the first one is on its way.
            assert_eq!(store.begin_reply(&one).unwrap(), Begun::Before(Replied::Sending));
            store.end_reply(&one, &came, Some("Ug.new")).unwrap();
            assert_eq!(store.begin_reply(&one).unwrap(), Begun::Before(came));
        }
        // The key of one answer does not serve for another.
        let other = Reply { comment: "Ux".into(), ..reply("press-one") };
        assert!(store.begin_reply(&other).is_err());

        let lines = store.audit("klip", Service::Youtube).unwrap();
        assert_eq!(lines.len(), 6);
        assert_eq!((&*lines[1].who, &*lines[1].what), ("Jana", "reply: sent"));
        assert_eq!(lines[1].answer.as_deref(), Some("to Ug, as Ug.new"));
    }

    #[test]
    fn the_wait_ends_ten_minutes_after_the_press() {
        let after = Duration::from_mins(10);
        for (now, left) in [(1000, 600), (1599, 1), (1600, 0), (9999, 0), (0, 1600)] {
            assert_eq!(wait(1000, now, after), left, "{now}");
        }
    }

    #[test]
    fn the_database_itself_holds_one_open_answer_to_a_comment() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        store.begin_reply(&reply("press-one")).unwrap();
        let add = |key: &str| {
            let sql = "INSERT INTO replies (key, clip, service, comment, who)
                       VALUES (?, 'klip', 'youtube', 'Ug', 'Jana')";
            store.db().execute(sql, [key])
        };
        assert!(add("press-two").is_err());
        assert_eq!(
            store.begin_reply(&reply("press-two")).unwrap(),
            Begun::Other { is_sending: true }
        );
        store.recover_replies().unwrap();
        assert!(add("press-two").is_err());
        assert_eq!(
            store.begin_reply(&reply("press-two")).unwrap(),
            Begun::Other { is_sending: false }
        );
        let decide = |clip, at| {
            let time = (crate::store::now() + at, Duration::from_mins(10));
            store.decide_reply(clip, "press-one", "Jana", false, time)
        };
        // The press was a moment ago; and a clock that was set back does not make it later.
        for at in [0, 590, -3600] {
            assert_eq!(decide("klip", at), Err(api::Error::Text(TOO_EARLY.into())), "{at}");
        }
        assert_eq!(decide("klip", 600), Ok(()));
        assert_eq!(store.begin_reply(&reply("press-two")).unwrap(), Begun::Go);
        assert_eq!(decide("x", 600), Err(api::Error::NotFound));
    }
}
