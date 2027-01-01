mod counts;
mod devices;
mod notes;
mod plans;
mod replies;

use std::collections::BTreeSet;
use std::fs::File;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cc_core::{Refusal, Service, State, Text, api};
use cc_publish::{Done, Failure};
pub use counts::{Count, Out};
use jiff::Timestamp;
pub use plans::{Plan, Seen};
pub use replies::{Begun, Reply};
use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior, params};

/// Each runs once, in this order. A new one goes to the end; none of these is ever changed.
const MIGRATIONS: [&str; 7] = [
    include_str!("../migrations/001_posts_and_audit.sql"),
    include_str!("../migrations/002_where_it_is_at_the_service.sql"),
    include_str!("../migrations/003_attempts.sql"),
    include_str!("../migrations/004_notes.sql"),
    include_str!("../migrations/005_counts_and_replies.sql"),
    include_str!("../migrations/006_plans.sql"),
    include_str!("../migrations/007_news.sql"),
];

/// What we know about the clips, in SQLite. Every change is one transaction with its audit line.
pub struct Store {
    db: Mutex<Connection>,
    /// Held for as long as the server lives, so that no other one works on the same data.
    _lock: File,
    most_a_day: u32,
}

/// A clip on one service, as it is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub state: State,
    pub text: Text,
    pub link: Option<String>,
    pub note: Option<String>,
    pub answer: Option<String>,
    /// Where the video is at the service. It may hold a session: it is for nobody's eyes.
    pub place: Option<String>,
    /// Unix time when the result became unknown.
    pub since: Option<i64>,
    pub by_hand: bool,
    /// Unix time when a person said that it is published.
    pub decided: Option<i64>,
    /// The number of the last press. Only [`Store::change`] counts it.
    pub attempt: i64,
}

/// One press. Whatever is written about its result is written with this, and refused when there was
/// another press since.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Attempt {
    pub clip: String,
    pub service: Service,
    pub number: i64,
}

/// What a change is about.
#[derive(Clone, Copy)]
enum About {
    /// The text, before a press.
    Text,
    /// A new attempt.
    Press,
    /// The result of this one.
    Attempt(i64),
}

const NO_TEXT: Text = Text { title: String::new(), text: String::new() };

/// So long a clip without its folder stays after a person has decided, for the case of a mistake.
const A_DAY: i64 = 24 * 60 * 60;

/// A line of the audit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Audit {
    pub at: String,
    pub who: String,
    pub what: String,
    pub text: Text,
    pub answer: Option<String>,
}

/// What a person has found on the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Looked {
    There,
    Missing,
    /// And the service has not answered whether it is.
    MissingAndSilent,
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
            "SELECT state, title, text, link, note, answer, place, since, by_hand,
                    decided, attempt
             FROM posts
             WHERE clip = ? AND service = ?",
        )?
        .query_row(params![of.clip, of.service.key()], |row| {
            let state: String = row.get(0)?;
            let state = State::from_key(&state).ok_or_else(|| {
                rusqlite::Error::InvalidColumnType(0, state, rusqlite::types::Type::Text)
            })?;
            let text = Text { title: row.get(1)?, text: row.get(2)? };
            Ok(Row {
                state,
                text,
                link: row.get(3)?,
                note: row.get(4)?,
                answer: row.get(5)?,
                place: row.get(6)?,
                since: row.get(7)?,
                by_hand: row.get(8)?,
                decided: row.get(9)?,
                attempt: row.get(10)?,
            })
        })
        .optional()?;
    Ok(row.unwrap_or_else(|| Row { text: of.proposal.clone(), ..Row::default() }))
}

fn write(db: &Transaction, of: Of, row: &Row, who: &str, what: &str) -> rusqlite::Result<()> {
    let (clip, service) = (of.clip, of.service.key());
    let Row { state, text, link, note, answer, place, since, .. } = row;
    let Row { by_hand, decided, attempt, .. } = row;
    db.execute(
        "INSERT OR REPLACE INTO posts (clip, service, state, title, text, link, note, answer, place, since, by_hand, decided, attempt)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![
            clip, service, state.key(), text.title, text.text, link, note, answer, place, since, by_hand, decided, attempt
        ],
    )?;
    db.execute(
        "INSERT INTO audit (who, clip, service, what, title, text, answer, attempt)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        params![who, clip, service, what, text.title, text.text, answer, attempt],
    )?;
    tracing::info!(who, clip, service, what, attempt, "kept");
    Ok(())
}

/// The text that went out with an attempt, from the audit. Before attempts had numbers the lines had
/// none, and the last of them is the one of the attempt 0.
fn sent(db: &Connection, attempt: &Attempt) -> rusqlite::Result<Option<Text>> {
    db.query_row(
        "SELECT title, text FROM audit
         WHERE clip = ? AND service = ? AND what = 'pressed' AND ifnull(attempt, 0) = ?
         ORDER BY id DESC LIMIT 1",
        params![attempt.clip, attempt.service.key(), attempt.number],
        |row| Ok(Text { title: row.get(0)?, text: row.get(1)? }),
    )
    .optional()
}

/// Makes a new attempt of a post, with the text that a person has seen and no other.
fn begin_attempt(row: &mut Row, seen: &Text) -> Result<(), api::Error> {
    let state = row.state.press().map_err(api::Error::State)?;
    if row.text != *seen {
        return Err(api::Error::Changed);
    }
    let (text, attempt) = (std::mem::take(&mut row.text), row.attempt);
    *row = Row { state, text, attempt, ..Row::default() };
    Ok(())
}

/// How often something can go out to one service in 24 hours, whoever or whatever asks for it. We
/// have about ten clips a month: more in a day is a mistake.
const MOST_A_DAY: u32 = 5;

fn not_too_many(db: &Connection, service: Service, most: u32) -> Result<(), api::Error> {
    let pressed: u32 = db
        .query_row(
            "SELECT count(*) FROM audit WHERE service = ? AND what = 'pressed'
             AND at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-1 day')",
            params![service.key()],
            |row| row.get(0),
        )
        .map_err(|e| broken(&e))?;
    if pressed >= most { Err(api::Error::State(Refusal::TooMany)) } else { Ok(()) }
}

/// Whether the clip has no open note newer than `seen`, the newest one that the person was shown.
fn all_notes_seen(db: &Connection, clip: &str, seen: i64) -> Result<(), api::Error> {
    let is_one = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM notes WHERE clip = ? AND id > ? AND state <> 'done')",
        params![clip, seen],
        |row| row.get(0),
    );
    if is_one.map_err(|e| broken(&e))? {
        return Err(api::Error::State(Refusal::UnseenNote));
    }
    Ok(())
}

/// Seconds since 1970.
pub fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    now.as_secs().cast_signed()
}

impl Row {
    /// How long nobody can say yet that the video is not there: the service may still be working.
    #[must_use]
    pub fn wait(&self, after: Duration) -> u32 {
        let Some(since) = self.since.filter(|_| self.state == State::Unknown) else { return 0 };
        let until = since.saturating_add_unsigned(after.as_secs());
        u32::try_from(until.saturating_sub(now())).unwrap_or(0)
    }
}

impl Store {
    /// # Errors
    /// When another server works in this folder, or its data are of a newer version.
    pub fn open(folder: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
        let lock = File::create(folder.join("lock"))?;
        lock.try_lock().map_err(|_| format!("another server works in {}", folder.display()))?;
        let mut db = Connection::open(folder.join("content-creator.db"))?;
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
        Ok(Self { db: Mutex::new(db), _lock: lock, most_a_day: MOST_A_DAY })
    }

    /// Another number than [`MOST_A_DAY`], for tests.
    #[must_use]
    pub fn with_most_a_day(self, most_a_day: u32) -> Self {
        Self { most_a_day, ..self }
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads, decides and writes with nobody in between. The number of the attempt is compared and
    /// counted here, for every change.
    fn change(
        &self,
        of: Of,
        about: About,
        who: &str,
        what: &str,
        decide: impl FnOnce(&mut Row, &Connection) -> Result<(), api::Error>,
    ) -> Result<Row, api::Error> {
        let mut db = self.db();
        let step = db.transaction_with_behavior(TransactionBehavior::Immediate);
        let step = step.map_err(|e| broken(&e))?;
        let mut row = read(&step, of).map_err(|e| broken(&e))?;
        let attempt = row.attempt;
        if let About::Attempt(number) = about
            && number != attempt
        {
            return Err(api::Error::State(Refusal::OldAttempt));
        }
        decide(&mut row, &step)?;
        row.attempt = if matches!(about, About::Press) { attempt + 1 } else { attempt };
        let kept = write(&step, of, &row, who, what).and_then(|()| step.commit());
        kept.map_err(|e| broken(&e))?;
        Ok(row)
    }

    /// A change of the result of one attempt.
    fn change_result(
        &self,
        attempt: &Attempt,
        who: &str,
        what: &str,
        decide: impl FnOnce(&mut Row, &Connection) -> Result<(), api::Error>,
    ) -> Result<Row, api::Error> {
        let Attempt { clip, service, number } = attempt;
        let of = Of { clip, service: *service, proposal: &NO_TEXT };
        self.change(of, About::Attempt(*number), who, what, decide)
    }

    /// How it stands with one attempt.
    ///
    /// # Errors
    /// When there was another press since.
    pub fn attempt(&self, attempt: &Attempt) -> Result<Row, api::Error> {
        let row =
            self.post(Of { clip: &attempt.clip, service: attempt.service, proposal: &NO_TEXT })?;
        if row.attempt == attempt.number {
            Ok(row)
        } else {
            Err(api::Error::State(Refusal::OldAttempt))
        }
    }

    /// # Errors
    /// When the database is broken.
    pub fn post(&self, of: Of) -> Result<Row, api::Error> {
        read(&self.db(), of).map_err(|e| broken(&e))
    }

    /// # Errors
    /// When the text is out, waits for its time, or somebody else changed it.
    pub fn save(&self, of: Of, who: &str, seen: &Text, text: Text) -> Result<Row, api::Error> {
        self.change(of, About::Text, who, "saved", |row, db| {
            plans::is_free(db, of)?;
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
    /// When it was pressed before, a plan waits, the text is not the one that the person has seen, or
    /// there is a note that they have not.
    pub fn press(&self, of: Of, who: &str, seen: &Text, seen_note: i64) -> Result<Row, api::Error> {
        self.change(of, About::Press, who, "pressed", |row, db| {
            plans::is_free(db, of)?;
            begin_attempt(row, seen)?;
            not_too_many(db, of.service, self.most_a_day)?;
            all_notes_seen(db, of.clip, seen_note)
        })
    }

    /// Before others can see the video at the service. The audit does not get it.
    ///
    /// # Errors
    /// When this attempt is not on its way.
    pub fn keep(&self, attempt: &Attempt, place: &str) -> Result<(), api::Error> {
        let kept = self.db().execute(
            "UPDATE posts SET place = ? WHERE clip = ? AND service = ? AND state = 'publishing'
             AND attempt = ?",
            params![place, attempt.clip, attempt.service.key(), attempt.number],
        );
        match kept.map_err(|e| broken(&e))? {
            1 => Ok(()),
            _ => Err(api::Error::State(Refusal::NothingToConfirm)),
        }
    }

    /// The result of the press.
    ///
    /// # Errors
    /// When this attempt is not on its way.
    pub fn finish(
        &self,
        attempt: &Attempt,
        result: Result<Done, Failure>,
    ) -> Result<Row, api::Error> {
        self.result(attempt, State::Publishing, result)
    }

    /// What the service said later about an attempt whose result was unknown. That it is out counts
    /// also when a person has said meanwhile that it is not there, or it would go out twice.
    ///
    /// # Errors
    /// When the result of this attempt is known, or there was another press since.
    pub fn settle(
        &self,
        attempt: &Attempt,
        result: Result<Done, Failure>,
    ) -> Result<Row, api::Error> {
        self.result(attempt, State::Unknown, result)
    }

    fn result(
        &self,
        attempt: &Attempt,
        from: State,
        result: Result<Done, Failure>,
    ) -> Result<Row, api::Error> {
        let (state, link, note, answer) = match result {
            Ok(done) => {
                (State::Published, done.link, done.note.map(|n| n.words().into()), done.answer)
            }
            Err(failure) if failure.is_certain() => {
                let note = failure.why().words().into();
                (State::Failed, None, Some(note), failure.answer().into())
            }
            Err(failure) => (State::Unknown, None, None, failure.answer().into()),
        };
        self.change_result(attempt, "server", state.key(), |row, db| {
            // A draft of this attempt is one that a person has called "not there".
            let is_corrected =
                (from, row.state, state) == (State::Unknown, State::Draft, State::Published);
            if row.state != from && !is_corrected {
                return Err(api::Error::State(Refusal::NothingToConfirm));
            }
            let is_open = state == State::Unknown;
            let mut text = std::mem::take(&mut row.text);
            if is_corrected {
                // The draft may have been changed since, and that is not what is out.
                text = sent(db, attempt).map_err(|e| broken(&e))?.unwrap_or(text);
            }
            *row = Row {
                state,
                text,
                link,
                note,
                answer: Some(answer),
                place: row.place.take().filter(|_| is_open),
                since: is_open.then(|| row.since.unwrap_or_else(now)),
                ..Row::default()
            };
            Ok(())
        })
    }

    /// Somebody looked at the account. That it is not there can be said only `after` some time.
    ///
    /// # Errors
    /// When the result was not unknown, or it is too early.
    pub fn looked(
        &self,
        attempt: &Attempt,
        who: &str,
        looked: Looked,
        after: Duration,
    ) -> Result<Row, api::Error> {
        let what = match looked {
            Looked::There => "looked: is there",
            Looked::Missing => "looked: is not there",
            Looked::MissingAndSilent => "looked: is not there, the service does not answer",
        };
        let is_there = looked == Looked::There;
        self.change_result(attempt, who, what, |row, _| {
            let state = row.state.looked(is_there).map_err(api::Error::State)?;
            if is_there {
                // All the rest stays, for the case that it was a mistake.
                (row.state, row.by_hand, row.decided) = (state, true, Some(now()));
            } else if row.wait(after) > 0 {
                return Err(api::Error::State(Refusal::TooEarly));
            } else {
                *row = Row { state, text: std::mem::take(&mut row.text), ..Row::default() };
            }
            Ok(())
        })
    }

    /// The clip is out by another way, so nothing of ours goes there any more. Nothing is sent.
    ///
    /// # Errors
    /// When it went out from here or may have, a plan waits, or there was another press since.
    pub fn already_out(&self, of: Of, who: &str, attempt: i64) -> Result<Row, api::Error> {
        self.change(of, About::Attempt(attempt), who, "looked: is out by another way", |row, db| {
            plans::is_free(db, of)?;
            let state = row.state.already_out().map_err(api::Error::State)?;
            let text = std::mem::take(&mut row.text);
            *row =
                Row { state, text, by_hand: true, decided: Some(now()), attempt, ..Row::default() };
            Ok(())
        })
    }

    /// "It is there" was a mistake.
    ///
    /// # Errors
    /// When the service itself has said it.
    pub fn take_back(&self, attempt: &Attempt, who: &str) -> Result<Row, api::Error> {
        self.change_result(attempt, who, "looked: taken back", |row, _| {
            row.state = row.state.take_back(row.by_hand).map_err(api::Error::State)?;
            (row.by_hand, row.decided) = (false, None);
            Ok(())
        })
    }

    /// At the start of the server: what was on its way when the last one ended may be out. The
    /// answer is every attempt whose result is not known.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn recover(&self) -> Result<Vec<Attempt>, api::Error> {
        for attempt in self.attempts("state = 'publishing'")? {
            self.change_result(&attempt, "server", "unknown", |row, _| {
                row.state = State::Unknown;
                row.since = Some(now());
                row.answer = Some("the server ended while it was publishing".into());
                Ok(())
            })?;
        }
        self.unknown()
    }

    /// Every attempt whose result is not known.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn unknown(&self) -> Result<Vec<Attempt>, api::Error> {
        self.attempts("state = 'unknown'")
    }

    /// The last attempts of which `which` is true, a condition in SQL.
    fn attempts(&self, which: &'static str) -> Result<Vec<Attempt>, api::Error> {
        let read = || -> rusqlite::Result<Vec<(String, String, i64)>> {
            let db = self.db();
            let mut all = db.prepare(&format!(
                "SELECT clip, service, attempt FROM posts WHERE {which} ORDER BY clip, service"
            ))?;
            let all = all.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            all.collect()
        };
        let all = read().map_err(|e| broken(&e))?.into_iter();
        let known = |(clip, service, number): (String, String, i64)| {
            Some(Attempt { clip, service: Service::from_key(&service)?, number })
        };
        all.map(|one| known(one).ok_or(api::Error::Server)).collect()
    }

    /// What somebody may still have to decide, also without the folder of the clip: the results that
    /// are open, the plans that wait, and for a day the results that a person has decided and may take
    /// back, and the plans by which nothing went out; those by the `clock` of the plans.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn open_posts(&self, clock: Timestamp) -> Result<Vec<(String, Service)>, api::Error> {
        let mut open = self.attempts("state IN ('publishing', 'unknown')")?;
        for attempt in self.attempts("state = 'published' AND by_hand = 1")? {
            let decided = self.attempt(&attempt)?.decided;
            if decided.is_some_and(|at| now() - at < A_DAY) {
                open.push(attempt);
            }
        }
        let mut open: Vec<_> = open.into_iter().map(|one| (one.clip, one.service)).collect();
        open.extend(self.open_plans(clock)?);
        open.sort_unstable();
        open.dedup();
        Ok(open)
    }

    /// The addresses of all that this page has put out there.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn links(&self, service: Service) -> Result<BTreeSet<String>, api::Error> {
        let read = || -> rusqlite::Result<BTreeSet<String>> {
            let db = self.db();
            let mut all =
                db.prepare("SELECT link FROM posts WHERE service = ? AND link IS NOT NULL")?;
            all.query_map([service.key()], |row| row.get(0))?.collect()
        };
        read().map_err(|e| broken(&e))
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
    use cc_publish::{Services, Settings, Videos};

    use super::*;

    /// Every row of a table with every value, as text.
    fn rows(db: &Connection, table: &str) -> Vec<String> {
        let mut all = db.prepare(&format!("SELECT * FROM {table} ORDER BY rowid")).unwrap();
        let width = all.column_count();
        let row = |row: &rusqlite::Row| {
            let values = (0..width).map(|at| row.get::<_, rusqlite::types::Value>(at));
            Ok(format!("{:?}", values.collect::<rusqlite::Result<Vec<_>>>()?))
        };
        all.query_map([], row).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    }

    #[test]
    fn migration_005_leaves_all_that_was_there_as_it_was() {
        const TABLES: [&str; 3] = ["posts", "audit", "notes"];
        let folder = tempfile::tempdir().unwrap();
        let db = Connection::open(folder.path().join("content-creator.db")).unwrap();
        for migration in &MIGRATIONS[..4] {
            db.execute_batch(migration).unwrap();
        }
        db.pragma_update(None, "user_version", 4).unwrap();
        db.execute_batch(
            "INSERT INTO posts (clip, service, state, title, text, link, note, answer, place, since,
                                by_hand, attempt, decided)
             VALUES ('a', 'youtube', 'published', 'Názov', 'Popis', 'https://www.youtube.com/shorts/x',
                     NULL, 'HTTP 200', NULL, NULL, 0, 2, NULL),
                    ('a', 'tiktok', 'unknown', '', 'Popis', NULL, 'n', 'x', '10 http://y', 17, 1, 1, 18);
             INSERT INTO audit (at, who, clip, service, what, title, text, answer, attempt)
             VALUES ('2026-12-28T10:00:00Z', 'Jana', 'a', 'youtube', 'pressed', 'Názov', 'Popis', NULL, NULL),
                    ('2026-12-28T10:01:00Z', 'server', 'a', 'youtube', 'published', 'Názov', 'Popis', 'x', 2);
             INSERT INTO notes (key, clip, fingerprint, seconds, text, who, state, taken)
             VALUES ('12345678', 'a', 'f', 3, 'Titulky', 'Jana', 'taken', '2026-12-28T10:02:00Z');",
        )
        .unwrap();
        let before = TABLES.map(|table| rows(&db, table));
        assert_eq!(before.each_ref().map(Vec::len), [2, 2, 1]);
        drop(db);

        let store = Store::open(folder.path()).unwrap();
        let db = store.db();
        assert_eq!(TABLES.map(|table| rows(&db, table)), before);
        assert!(rows(&db, "counts").is_empty() && rows(&db, "replies").is_empty());
        let version: u32 = db.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version as usize, MIGRATIONS.len());
        // The audit is still only added to.
        assert!(db.execute("DELETE FROM audit", []).is_err());
        drop(db);
        assert_eq!(store.out(Service::Youtube).unwrap().len(), 1);
    }

    #[test]
    fn migration_006_leaves_all_that_was_there_as_it_was() {
        const TABLES: [&str; 6] = ["posts", "audit", "notes", "counts", "replies", "revoked"];
        let folder = tempfile::tempdir().unwrap();
        let db = Connection::open(folder.path().join("content-creator.db")).unwrap();
        for migration in &MIGRATIONS[..5] {
            db.execute_batch(migration).unwrap();
        }
        db.pragma_update(None, "user_version", 5).unwrap();
        db.execute_batch(
            "INSERT INTO posts (clip, service, state, title, text, link, note, answer, place, since,
                                by_hand, attempt, decided)
             VALUES ('a', 'youtube', 'published', 'Názov', 'Popis', 'https://www.youtube.com/shorts/x',
                     NULL, 'HTTP 200', NULL, NULL, 0, 2, NULL),
                    ('a', 'tiktok', 'unknown', '', 'Popis', NULL, 'n', 'x', '10 http://y', 17, 1, 1, 18),
                    ('b', 'youtube', 'draft', 'Názov', 'Iný', NULL, NULL, NULL, NULL, NULL, 0, 0, NULL);
             INSERT INTO audit (at, who, clip, service, what, title, text, answer, attempt)
             VALUES ('2026-12-28T10:00:00Z', 'Jana', 'a', 'youtube', 'pressed', 'Názov', 'Popis', NULL, NULL),
                    ('2026-12-28T10:01:00Z', 'server', 'a', 'youtube', 'published', 'Názov', 'Popis', 'x', 2);
             INSERT INTO notes (key, clip, fingerprint, seconds, text, who, state, taken)
             VALUES ('12345678', 'a', 'f', 3, 'Titulky', 'Jana', 'taken', '2026-12-28T10:02:00Z');
             INSERT INTO counts VALUES
                 ('a', 'youtube', '2026-12-28', 'x', '2026-12-28T10:00:00Z', 5, 0, NULL, 1, 2, '2026-12-26');
             INSERT INTO replies (key, clip, service, comment, who, at, state, why, decided)
             VALUES ('12345678', 'a', 'youtube', 'c', 'Jana', '2026-12-28T10:00:00Z', 'unknown', NULL, 'there');
             INSERT INTO revoked VALUES ('youtube', 17);",
        )
        .unwrap();
        let before = TABLES.map(|table| rows(&db, table));
        assert_eq!(before.each_ref().map(Vec::len), [3, 2, 1, 1, 1, 1]);
        drop(db);

        let store = Store::open(folder.path()).unwrap();
        let db = store.db();
        assert_eq!(TABLES.map(|table| rows(&db, table)), before);
        assert!(rows(&db, "plans").is_empty());
        let version: u32 = db.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version as usize, MIGRATIONS.len());
        assert!(db.execute("DELETE FROM audit", []).is_err());
    }

    #[test]
    fn migration_007_leaves_all_that_was_there_as_it_was() {
        const TABLES: [&str; 7] =
            ["posts", "audit", "notes", "counts", "replies", "revoked", "plans"];
        let folder = tempfile::tempdir().unwrap();
        let db = Connection::open(folder.path().join("content-creator.db")).unwrap();
        for migration in &MIGRATIONS[..6] {
            db.execute_batch(migration).unwrap();
        }
        db.pragma_update(None, "user_version", 6).unwrap();
        db.execute_batch(
            "INSERT INTO posts (clip, service, state, title, text, by_hand, attempt)
             VALUES ('a', 'youtube', 'draft', 'Názov', 'Popis', 0, 2);
             INSERT INTO audit (at, who, clip, service, what, title, text, answer, attempt)
             VALUES ('2026-12-28T10:00:00Z', 'Jana', 'a', 'youtube', 'pressed', 'Názov', 'Popis', NULL, 2);
             INSERT INTO notes (key, clip, fingerprint, seconds, text, who, state, taken)
             VALUES ('12345678', 'a', 'f', 3, 'Titulky', 'Jana', 'taken', '2026-12-28T10:02:00Z');
             INSERT INTO counts VALUES
                 ('a', 'youtube', '2026-12-28', 'x', '2026-12-28T10:00:00Z', 5, 0, NULL, 1, 2, '2026-12-26');
             INSERT INTO replies (key, clip, service, comment, who, at, state, why, decided)
             VALUES ('12345678', 'a', 'youtube', 'c', 'Jana', '2026-12-28T10:00:00Z', 'unknown', NULL, 'there');
             INSERT INTO revoked VALUES ('youtube', 17);
             INSERT INTO plans (clip, service, at, who, fingerprint, title, text, visibility, after_note)
             VALUES ('a', 'youtube', 1800000000, 'Jana', 'f', 'Názov', 'Popis', 'public', 1);",
        )
        .unwrap();
        let before = TABLES.map(|table| rows(&db, table));
        assert_eq!(before.each_ref().map(Vec::len), [1; 7]);
        drop(db);

        let store = Store::open(folder.path()).unwrap();
        let db = store.db();
        assert_eq!(TABLES.map(|table| rows(&db, table)), before);
        for new in ["devices", "told", "told_begun", "news"] {
            assert!(rows(&db, new).is_empty(), "{new}");
        }
        assert!(db.execute("DELETE FROM audit", []).is_err());
    }

    fn text(text: &str) -> Text {
        Text { title: String::new(), text: text.into() }
    }

    fn of(proposal: &Text) -> Of<'_> {
        Of { clip: "klip", service: Service::Instagram, proposal }
    }

    /// A certain one cannot just be written: it has to happen.
    fn failure(is_certain: bool) -> Failure {
        if !is_certain {
            return Failure::unknown("HTTP 500");
        }
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("clip.mp4"), "x").unwrap();
        let video = Videos::default().open(&folder.path().join("clip.mp4")).unwrap();
        let settings = Settings::all_at("http://127.0.0.1:9");
        let services = Services::new(None, settings).unwrap();
        let press = async {
            services.publish(Service::Youtube, &video, &text("a"), &|_| Ok(())).await.unwrap_err()
        };
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(press)
    }

    /// The press with this number.
    fn no(number: i64) -> Attempt {
        Attempt { clip: "klip".into(), service: Service::Instagram, number }
    }

    fn store() -> (tempfile::TempDir, Store) {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("data")).unwrap();
        (folder, store)
    }

    #[test]
    fn what_is_saved_is_there_after_a_restart() {
        let (folder, store) = store();
        let (one, two) = (text("návrh"), text("opravený"));
        assert_eq!(store.post(of(&one)).unwrap().text, one);
        store.save(of(&one), "a", &one, two.clone()).unwrap();
        drop(store);
        let store = Store::open(&folder.path().join("data")).unwrap();
        assert_eq!(store.post(of(&one)).unwrap().text, two);
        assert_eq!(store.save(of(&one), "b", &one, text("x")), Err(api::Error::Changed));
    }

    #[test]
    fn of_many_presses_at_once_one_counts() {
        let (_folder, store) = store();
        let one = text("a");
        let good = std::thread::scope(|scope| {
            let press = || store.press(of(&one), "a", &one, 0).is_ok();
            let all: Vec<_> = (0..16).map(|_| scope.spawn(press)).collect();
            all.into_iter().map(|t| t.join().unwrap()).filter(|good| *good).count()
        });
        assert_eq!(good, 1);
        assert_eq!(store.audit("klip", Service::Instagram).unwrap().len(), 1);
    }

    #[test]
    fn no_more_than_a_few_go_out_in_a_day() {
        let (_folder, store) = store();
        let one = text("a");
        let press = |clip: &str, service| {
            store.press(Of { clip, service, proposal: &one }, "Jana", &one, 0).map(|_| ())
        };
        for number in 0..MOST_A_DAY {
            press(&format!("klip-{number}"), Service::Tiktok).unwrap();
        }
        assert_eq!(press("dalsi", Service::Tiktok), Err(api::Error::State(Refusal::TooMany)));
        // Nothing is left of the refused one, and the other services go on.
        let of = Of { clip: "dalsi", service: Service::Tiktok, proposal: &one };
        assert_eq!(store.post(of).unwrap().state, State::Draft);
        press("dalsi", Service::Youtube).unwrap();
        let day = "UPDATE audit SET at = strftime('%Y-%m-%dT%H:%M:%SZ', at, '-1 day')";
        // Only here: nobody can change the audit.
        store.db().execute("DROP TRIGGER audit_is_not_changed", []).unwrap();
        store.db().execute(day, []).unwrap();
        press("dalsi", Service::Tiktok).unwrap();
    }

    #[test]
    fn only_the_text_that_was_seen_goes_out() {
        let (_folder, store) = store();
        let one = text("a");
        assert_eq!(store.press(of(&one), "a", &text("b"), 0), Err(api::Error::Changed));
        assert_eq!(store.post(of(&one)).unwrap().state, State::Draft);
    }

    #[test]
    fn a_certain_failure_can_be_pressed_again_and_an_unknown_one_not() {
        let (_folder, store) = store();
        let one = text("a");
        store.press(of(&one), "a", &one, 0).unwrap();
        assert_eq!(store.finish(&no(1), Err(failure(true))).unwrap().state, State::Failed);
        store.press(of(&one), "a", &one, 0).unwrap();
        assert_eq!(store.finish(&no(2), Err(failure(false))).unwrap().state, State::Unknown);
        let refused = Err(api::Error::State(Refusal::LookFirst));
        assert_eq!(store.press(of(&one), "a", &one, 0), refused);
        assert_eq!(store.save(of(&one), "a", &one, text("b")), refused);
        let early = store.looked(&no(2), "a", Looked::Missing, Duration::from_mins(30));
        assert_eq!(early, Err(api::Error::State(Refusal::TooEarly)));
        store.looked(&no(2), "a", Looked::Missing, Duration::ZERO).unwrap();
        store.press(of(&one), "a", &one, 0).unwrap();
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
        store.press(of(&one), "a", &one, 0).unwrap();
        store.keep(&no(1), "17890").unwrap();
        drop(store);
        let store = Store::open(&folder.path().join("data")).unwrap();
        let lost = store.recover().unwrap();
        assert_eq!(lost, [no(1)]);
        assert_eq!(store.attempt(&no(1)).unwrap().place.as_deref(), Some("17890"));
        let row = store.post(of(&one)).unwrap();
        assert_eq!((row.state, &row.text), (State::Unknown, &one));
        let wait = row.wait(Duration::from_mins(30));
        assert!((1790..=1800).contains(&wait), "{wait}");
        // The address of an upload is not for the audit.
        let audit = store.audit("klip", Service::Instagram).unwrap();
        assert!(!format!("{audit:?}").contains("17890"));

        // The one that ended comes late with its result, and the service says something else.
        let late = store.finish(&no(1), Err(failure(true)));
        assert_eq!(late, Err(api::Error::State(Refusal::NothingToConfirm)));
        let done = Done { link: None, note: None, answer: "PUBLISHED".into() };
        assert_eq!(store.settle(&no(1), Ok(done)).unwrap().state, State::Published);
        assert!(store.take_back(&no(1), "a").is_err(), "the service said it");
    }

    #[test]
    fn a_mistake_can_be_taken_back() {
        let (_folder, store) = store();
        let one = text("a");
        store.press(of(&one), "a", &one, 0).unwrap();
        store.keep(&no(1), "17890").unwrap();
        store.finish(&no(1), Err(failure(false))).unwrap();
        let there = store.looked(&no(1), "a", Looked::There, Duration::from_mins(30)).unwrap();
        assert_eq!((there.state, there.by_hand), (State::Published, true));
        let back = store.take_back(&no(1), "a").unwrap();
        assert_eq!((back.state, back.place.as_deref()), (State::Unknown, Some("17890")));
        // The time runs from the press, not from the mistake.
        assert_eq!(back.since, there.since);
        assert!(store.take_back(&no(1), "a").is_err());
    }

    #[test]
    fn two_servers_do_not_work_on_the_same_data() {
        let (folder, store) = store();
        assert!(Store::open(&folder.path().join("data")).is_err());
        drop(store);
        assert!(Store::open(&folder.path().join("data")).is_ok());
    }

    #[test]
    fn data_of_the_first_version_are_carried_over() {
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let old = Connection::open(data.join("content-creator.db")).unwrap();
        old.execute_batch(MIGRATIONS[0]).unwrap();
        old.execute_batch(
            "INSERT INTO posts VALUES ('klip', 'instagram', 'draft', '', 'a', NULL, NULL, NULL);
             PRAGMA user_version = 1;",
        )
        .unwrap();
        drop(old);
        let row = Store::open(&data).unwrap().post(of(&text("b"))).unwrap();
        assert_eq!((row.text, row.place, row.by_hand), (text("a"), None, false));
    }

    #[test]
    fn the_audit_cannot_be_changed() {
        let (_folder, store) = store();
        let one = text("a");
        store.press(of(&one), "a", &one, 0).unwrap();
        assert!(store.db().execute("DELETE FROM audit", []).is_err());
        assert!(store.db().execute("UPDATE audit SET who = 'b'", []).is_err());
    }

    #[test]
    fn a_newer_database_is_left_alone() {
        let (folder, store) = store();
        store.db().pragma_update(None, "user_version", 99).unwrap();
        drop(store);
        assert!(Store::open(&folder.path().join("data")).is_err());
    }

    #[test]
    fn nothing_about_an_old_attempt_is_written_onto_a_new_one() {
        let (_folder, store) = store();
        let one = text("a");
        let done = || Ok(Done { link: None, note: None, answer: "PUBLISHED".into() });
        let old = Err(api::Error::State(Refusal::OldAttempt));
        assert_eq!(store.press(of(&one), "a", &one, 0).unwrap().attempt, 1);
        store.finish(&no(1), Err(failure(true))).unwrap();
        // A change of the text is no new attempt, and does not lose the number.
        let two = text("b");
        assert_eq!(store.save(of(&one), "a", &one, two.clone()).unwrap().attempt, 1);
        assert_eq!(store.press(of(&one), "a", &two, 0).unwrap().attempt, 2);

        assert!(store.keep(&no(1), "old").is_err());
        assert_eq!(store.finish(&no(1), done()), old);
        store.finish(&no(2), Err(failure(false))).unwrap();
        let before = store.post(of(&one)).unwrap();
        assert_eq!(store.settle(&no(1), done()), old);
        assert_eq!(store.settle(&no(1), Err(failure(true))), old);
        for looked in [Looked::There, Looked::Missing, Looked::MissingAndSilent] {
            assert_eq!(store.looked(&no(1), "a", looked, Duration::ZERO), old);
        }
        assert_eq!(store.attempt(&no(1)), old);
        assert_eq!(store.post(of(&one)).unwrap(), before);
        store.looked(&no(2), "a", Looked::There, Duration::ZERO).unwrap();
        assert_eq!(store.take_back(&no(1), "a"), old);
        assert!(store.take_back(&no(2), "a").is_ok());
    }

    #[test]
    fn that_it_is_out_counts_also_after_a_person_has_said_no() {
        let (_folder, store) = store();
        let one = text("a");
        store.press(of(&one), "a", &one, 0).unwrap();
        store.finish(&no(1), Err(failure(false))).unwrap();
        store.looked(&no(1), "a", Looked::MissingAndSilent, Duration::ZERO).unwrap();
        assert!(store.settle(&no(1), Err(failure(true))).is_err(), "it is a draft already");
        let done = Done { link: None, note: None, answer: "PUBLISHED".into() };
        assert_eq!(store.settle(&no(1), Ok(done)).unwrap().state, State::Published);
        assert!(store.press(of(&one), "a", &one, 0).is_err());
    }

    #[test]
    fn a_late_yes_is_about_the_text_that_went_out() {
        let (_folder, store) = store();
        let (one, two) = (text("a"), text("opravený"));
        store.press(of(&one), "a", &one, 0).unwrap();
        store.finish(&no(1), Err(failure(false))).unwrap();
        store.looked(&no(1), "a", Looked::Missing, Duration::ZERO).unwrap();
        store.save(of(&one), "a", &one, two.clone()).unwrap();
        let done = Done { link: None, note: None, answer: "PUBLISHED".into() };
        assert_eq!(store.settle(&no(1), Ok(done)).unwrap().text, one);
        assert_eq!(store.post(of(&two)).unwrap().text, one);
        let audit = store.audit("klip", Service::Instagram).unwrap();
        let last: Vec<_> = audit.iter().rev().take(2).map(|a| (&*a.what, &a.text)).collect();
        assert_eq!(last, [("published", &one), ("saved", &two)]);
    }
}
