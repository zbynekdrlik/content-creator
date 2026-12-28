use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use cc_core::{Refusal, Service, State, Text, api};
use cc_publish::{Done, Failure};
use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior, params};

/// Each runs once, in this order. A new one goes to the end; none of these is ever changed.
const MIGRATIONS: [&str; 1] = [include_str!("../migrations/001_posts_and_audit.sql")];

/// What we know about the clips, in SQLite. Every change is one transaction with its audit line.
pub struct Store(Mutex<Connection>);

/// A clip on one service, as it is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub state: State,
    pub text: Text,
    pub link: Option<String>,
    pub note: Option<String>,
    pub answer: Option<String>,
}

/// A line of the audit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Audit {
    pub at: String,
    pub who: String,
    pub what: String,
    pub text: Text,
    pub answer: Option<String>,
}

/// Which post, and what `clip.json` proposes for it.
#[derive(Clone, Copy)]
pub struct Of<'a> {
    pub clip: &'a str,
    pub service: Service,
    pub proposal: &'a Text,
}

fn broken(error: &rusqlite::Error) -> api::Error {
    tracing::error!(%error, "the database");
    api::Error::Server
}

fn read(db: &Connection, of: Of) -> rusqlite::Result<Row> {
    let row = db
        .prepare_cached(
            "SELECT state, title, text, link, note, answer FROM posts WHERE clip = ? AND service = ?",
        )?
        .query_row(params![of.clip, of.service.key()], |row| {
            let state: String = row.get(0)?;
            let state = State::from_key(&state).ok_or_else(|| {
                rusqlite::Error::InvalidColumnType(0, state, rusqlite::types::Type::Text)
            })?;
            let text = Text { title: row.get(1)?, text: row.get(2)? };
            Ok(Row { state, text, link: row.get(3)?, note: row.get(4)?, answer: row.get(5)? })
        })
        .optional()?;
    Ok(row.unwrap_or_else(|| Row { text: of.proposal.clone(), ..Row::default() }))
}

fn write(db: &Transaction, of: Of, row: &Row, who: &str, what: &str) -> rusqlite::Result<()> {
    let (clip, service) = (of.clip, of.service.key());
    let Row { state, text, link, note, answer } = row;
    db.execute(
        "INSERT OR REPLACE INTO posts (clip, service, state, title, text, link, note, answer)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        params![clip, service, state.key(), text.title, text.text, link, note, answer],
    )?;
    db.execute(
        "INSERT INTO audit (who, clip, service, what, title, text, answer)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![who, clip, service, what, text.title, text.text, answer],
    )?;
    tracing::info!(who, clip, service, what, "kept");
    Ok(())
}

impl Store {
    /// # Errors
    /// When the file cannot be used, or was written by a newer version of this program.
    pub fn open(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let mut db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        // A press that is written down stays so when the power goes.
        db.pragma_update(None, "synchronous", "FULL")?;
        let done: u32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let done = usize::try_from(done)?;
        if done > MIGRATIONS.len() {
            return Err(format!("the database is of a newer version ({done})").into());
        }
        for (number, migration) in MIGRATIONS.iter().enumerate().skip(done) {
            let step = db.transaction()?;
            step.execute_batch(migration)?;
            step.pragma_update(None, "user_version", u32::try_from(number + 1)?)?;
            step.commit()?;
        }
        Ok(Self(Mutex::new(db)))
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads, decides and writes with nobody in between.
    fn change(
        &self,
        of: Of,
        who: &str,
        what: &str,
        decide: impl FnOnce(&mut Row) -> Result<(), api::Error>,
    ) -> Result<Row, api::Error> {
        let mut db = self.db();
        let step = db.transaction_with_behavior(TransactionBehavior::Immediate);
        let step = step.map_err(|e| broken(&e))?;
        let mut row = read(&step, of).map_err(|e| broken(&e))?;
        decide(&mut row)?;
        let kept = write(&step, of, &row, who, what).and_then(|()| step.commit());
        kept.map_err(|e| broken(&e))?;
        Ok(row)
    }

    /// # Errors
    /// When the database is broken.
    pub fn post(&self, of: Of) -> Result<Row, api::Error> {
        read(&self.db(), of).map_err(|e| broken(&e))
    }

    /// # Errors
    /// When the text is out or somebody else changed it.
    pub fn save(&self, of: Of, who: &str, seen: &Text, text: Text) -> Result<Row, api::Error> {
        self.change(of, who, "saved", |row| {
            row.state.edit().map_err(api::Error::State)?;
            if row.text != *seen {
                return Err(api::Error::Changed);
            }
            row.text = text;
            Ok(())
        })
    }

    /// Whoever gets `Ok` here has to publish the text of the answer, and nobody else gets one.
    ///
    /// # Errors
    /// When it was pressed before, or the text is not the one that the person has seen.
    pub fn press(&self, of: Of, who: &str, seen: &Text) -> Result<Row, api::Error> {
        self.change(of, who, "pressed", |row| {
            let state = row.state.press().map_err(api::Error::State)?;
            if row.text != *seen {
                return Err(api::Error::Changed);
            }
            *row = Row { state, text: std::mem::take(&mut row.text), ..Row::default() };
            Ok(())
        })
    }

    /// # Errors
    /// When the database is broken.
    pub fn finish(&self, of: Of, result: Result<Done, Failure>) -> Result<Row, api::Error> {
        let (state, link, note, answer) = match result {
            Ok(done) => {
                (State::Published, done.link, done.note.map(|n| n.words().into()), done.answer)
            }
            Err(Failure { is_certain: true, why, answer }) => {
                (State::Failed, None, Some(why.words().into()), answer)
            }
            Err(failure) => (State::Unknown, None, None, failure.answer),
        };
        self.change(of, "server", state.key(), |row| {
            let text = std::mem::take(&mut row.text);
            *row = Row { state, text, link, note, answer: Some(answer) };
            Ok(())
        })
    }

    /// Somebody looked at the account.
    ///
    /// # Errors
    /// When the result was not unknown.
    pub fn looked(&self, of: Of, who: &str, is_there: bool) -> Result<Row, api::Error> {
        let what = if is_there { "looked: is there" } else { "looked: is not there" };
        self.change(of, who, what, |row| {
            let state = row.state.looked(is_there).map_err(api::Error::State)?;
            *row = Row { state, text: std::mem::take(&mut row.text), ..Row::default() };
            Ok(())
        })
    }

    /// At the start of the server: what was on its way when the last one ended may be out.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn recover(&self) -> Result<(), api::Error> {
        let on_the_way = || -> rusqlite::Result<Vec<(String, String)>> {
            let db = self.db();
            let mut all =
                db.prepare("SELECT clip, service FROM posts WHERE state = 'publishing'")?;
            let all = all.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            all.collect()
        };
        for (clip, service) in on_the_way().map_err(|e| broken(&e))? {
            let service = Service::from_key(&service).ok_or(api::Error::Server)?;
            let of = Of { clip: &clip, service, proposal: &Text::default() };
            self.change(of, "server", "unknown", |row| {
                if row.state != State::Publishing {
                    return Err(api::Error::State(Refusal::NothingToConfirm));
                }
                row.state = State::Unknown;
                row.answer = Some("the server ended while it was publishing".into());
                Ok(())
            })?;
        }
        Ok(())
    }

    /// The oldest first.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn audit(&self, clip: &str, service: Service) -> Result<Vec<Audit>, api::Error> {
        let read = || -> rusqlite::Result<Vec<Audit>> {
            let db = self.db();
            let mut all = db.prepare(
                "SELECT at, who, what, title, text, answer FROM audit
                 WHERE clip = ? AND service = ? ORDER BY id",
            )?;
            let all = all.query_map(params![clip, service.key()], |row| {
                let text = Text { title: row.get(3)?, text: row.get(4)? };
                Ok(Audit {
                    at: row.get(0)?,
                    who: row.get(1)?,
                    what: row.get(2)?,
                    text,
                    answer: row.get(5)?,
                })
            })?;
            all.collect()
        };
        read().map_err(|e| broken(&e))
    }
}

#[cfg(test)]
mod tests {
    use cc_publish::Why;

    use super::*;

    fn text(text: &str) -> Text {
        Text { title: String::new(), text: text.into() }
    }

    fn of(proposal: &Text) -> Of<'_> {
        Of { clip: "klip", service: Service::Instagram, proposal }
    }

    fn failure(is_certain: bool) -> Failure {
        Failure { is_certain, why: Why::Unreachable, answer: "HTTP 500".into() }
    }

    fn store() -> (tempfile::TempDir, Store) {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("db")).unwrap();
        (folder, store)
    }

    #[test]
    fn what_is_saved_is_there_after_a_restart() {
        let (folder, store) = store();
        let (one, two) = (text("návrh"), text("opravený"));
        assert_eq!(store.post(of(&one)).unwrap().text, one);
        store.save(of(&one), "a", &one, two.clone()).unwrap();
        drop(store);
        let store = Store::open(&folder.path().join("db")).unwrap();
        assert_eq!(store.post(of(&one)).unwrap().text, two);
        assert_eq!(store.save(of(&one), "b", &one, text("x")), Err(api::Error::Changed));
    }

    #[test]
    fn of_many_presses_at_once_one_counts() {
        let (_folder, store) = store();
        let one = text("a");
        let good = std::thread::scope(|scope| {
            let press = || store.press(of(&one), "a", &one).is_ok();
            let all: Vec<_> = (0..16).map(|_| scope.spawn(press)).collect();
            all.into_iter().map(|t| t.join().unwrap()).filter(|good| *good).count()
        });
        assert_eq!(good, 1);
        assert_eq!(store.audit("klip", Service::Instagram).unwrap().len(), 1);
    }

    #[test]
    fn only_the_text_that_was_seen_goes_out() {
        let (_folder, store) = store();
        let one = text("a");
        assert_eq!(store.press(of(&one), "a", &text("b")), Err(api::Error::Changed));
        assert_eq!(store.post(of(&one)).unwrap().state, State::Draft);
    }

    #[test]
    fn a_certain_failure_can_be_pressed_again_and_an_unknown_one_not() {
        let (_folder, store) = store();
        let one = text("a");
        store.press(of(&one), "a", &one).unwrap();
        assert_eq!(store.finish(of(&one), Err(failure(true))).unwrap().state, State::Failed);
        store.press(of(&one), "a", &one).unwrap();
        assert_eq!(store.finish(of(&one), Err(failure(false))).unwrap().state, State::Unknown);
        let refused = Err(api::Error::State(Refusal::LookFirst));
        assert_eq!(store.press(of(&one), "a", &one), refused);
        assert_eq!(store.save(of(&one), "a", &one, text("b")), refused);
        store.looked(of(&one), "a", false).unwrap();
        store.press(of(&one), "a", &one).unwrap();
        let what: Vec<_> =
            store.audit("klip", Service::Instagram).unwrap().into_iter().map(|a| a.what).collect();
        assert_eq!(
            what,
            ["pressed", "failed", "pressed", "unknown", "looked: is not there", "pressed"]
        );
    }

    #[test]
    fn what_was_on_its_way_at_the_end_is_unknown() {
        let (folder, store) = store();
        let one = text("a");
        store.press(of(&one), "a", &one).unwrap();
        drop(store);
        let store = Store::open(&folder.path().join("db")).unwrap();
        store.recover().unwrap();
        let row = store.post(of(&one)).unwrap();
        assert_eq!((row.state, row.text), (State::Unknown, one));
    }

    #[test]
    fn the_audit_cannot_be_changed() {
        let (_folder, store) = store();
        let one = text("a");
        store.press(of(&one), "a", &one).unwrap();
        assert!(store.db().execute("DELETE FROM audit", []).is_err());
        assert!(store.db().execute("UPDATE audit SET who = 'b'", []).is_err());
    }

    #[test]
    fn a_newer_database_is_left_alone() {
        let (folder, store) = store();
        store.db().pragma_update(None, "user_version", 99).unwrap();
        drop(store);
        assert!(Store::open(&folder.path().join("db")).is_err());
    }
}
