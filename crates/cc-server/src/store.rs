use std::fs::File;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cc_core::{Refusal, Service, State, Text, api};
use cc_publish::{Done, Failure};
use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior, params};

/// Each runs once, in this order. A new one goes to the end; none of these is ever changed.
const MIGRATIONS: [&str; 2] = [
    include_str!("../migrations/001_posts_and_audit.sql"),
    include_str!("../migrations/002_where_it_is_at_the_service.sql"),
];

/// What we know about the clips, in SQLite. Every change is one transaction with its audit line.
pub struct Store {
    db: Mutex<Connection>,
    /// Held for as long as the server lives, so that no other one works on the same data.
    _lock: File,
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
}

/// A video whose result is not known, and where to ask for it.
pub struct Lost {
    pub clip: String,
    pub service: Service,
    pub place: String,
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
            "SELECT state, title, text, link, note, answer, place, since, by_hand FROM posts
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
            })
        })
        .optional()?;
    Ok(row.unwrap_or_else(|| Row { text: of.proposal.clone(), ..Row::default() }))
}

fn write(db: &Transaction, of: Of, row: &Row, who: &str, what: &str) -> rusqlite::Result<()> {
    let (clip, service) = (of.clip, of.service.key());
    let Row { state, text, link, note, answer, place, since, by_hand } = row;
    db.execute(
        "INSERT OR REPLACE INTO posts (clip, service, state, title, text, link, note, answer, place, since, by_hand)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![
            clip, service, state.key(), text.title, text.text, link, note, answer, place, since, by_hand
        ],
    )?;
    db.execute(
        "INSERT INTO audit (who, clip, service, what, title, text, answer)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![who, clip, service, what, text.title, text.text, answer],
    )?;
    tracing::info!(who, clip, service, what, "kept");
    Ok(())
}

/// Seconds since 1970.
fn now() -> i64 {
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
        Ok(Self { db: Mutex::new(db), _lock: lock })
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// Before others can see the video at the service. The audit does not get it.
    ///
    /// # Errors
    /// When the clip is not on its way.
    pub fn keep(&self, of: Of, place: &str) -> Result<(), api::Error> {
        let kept = self.db().execute(
            "UPDATE posts SET place = ? WHERE clip = ? AND service = ? AND state = 'publishing'",
            params![place, of.clip, of.service.key()],
        );
        match kept.map_err(|e| broken(&e))? {
            1 => Ok(()),
            _ => Err(api::Error::State(Refusal::NothingToConfirm)),
        }
    }

    /// The result of the press.
    ///
    /// # Errors
    /// When the clip is not on its way: somebody else has decided about it.
    pub fn finish(&self, of: Of, result: Result<Done, Failure>) -> Result<Row, api::Error> {
        self.result(of, State::Publishing, result)
    }

    /// What the service said later about a video whose result was unknown.
    ///
    /// # Errors
    /// When the result is not unknown any more.
    pub fn settle(&self, of: Of, result: Result<Done, Failure>) -> Result<Row, api::Error> {
        self.result(of, State::Unknown, result)
    }

    fn result(
        &self,
        of: Of,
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
        self.change(of, "server", state.key(), |row| {
            if row.state != from {
                return Err(api::Error::State(Refusal::NothingToConfirm));
            }
            let is_open = state == State::Unknown;
            *row = Row {
                state,
                text: std::mem::take(&mut row.text),
                link,
                note,
                answer: Some(answer),
                place: row.place.take().filter(|_| is_open),
                since: is_open.then(|| row.since.unwrap_or_else(now)),
                by_hand: false,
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
        of: Of,
        who: &str,
        is_there: bool,
        after: Duration,
    ) -> Result<Row, api::Error> {
        let what = if is_there { "looked: is there" } else { "looked: is not there" };
        self.change(of, who, what, |row| {
            let state = row.state.looked(is_there).map_err(api::Error::State)?;
            if is_there {
                // All the rest stays, for the case that it was a mistake.
                (row.state, row.by_hand) = (state, true);
            } else if row.wait(after) > 0 {
                return Err(api::Error::State(Refusal::TooEarly));
            } else {
                *row = Row { state, text: std::mem::take(&mut row.text), ..Row::default() };
            }
            Ok(())
        })
    }

    /// "It is there" was a mistake.
    ///
    /// # Errors
    /// When the service itself has said it.
    pub fn take_back(&self, of: Of, who: &str) -> Result<Row, api::Error> {
        self.change(of, who, "looked: taken back", |row| {
            row.state = row.state.take_back(row.by_hand).map_err(api::Error::State)?;
            row.by_hand = false;
            Ok(())
        })
    }

    /// At the start of the server: what was on its way when the last one ended may be out. The
    /// answer is everything that the services can still be asked for.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn recover(&self) -> Result<Vec<Lost>, api::Error> {
        for (clip, service, _) in self.in_state(State::Publishing)? {
            let of = Of { clip: &clip, service, proposal: &Text::default() };
            self.change(of, "server", "unknown", |row| {
                row.state = State::Unknown;
                row.since = Some(now());
                row.answer = Some("the server ended while it was publishing".into());
                Ok(())
            })?;
        }
        let lost = self.in_state(State::Unknown)?.into_iter();
        let lost =
            lost.filter_map(|(clip, service, place)| Some(Lost { clip, service, place: place? }));
        Ok(lost.collect())
    }

    fn in_state(&self, state: State) -> Result<Vec<(String, Service, Option<String>)>, api::Error> {
        let read = || -> rusqlite::Result<Vec<(String, String, Option<String>)>> {
            let db = self.db();
            let mut all = db.prepare("SELECT clip, service, place FROM posts WHERE state = ?")?;
            let all =
                all.query_map([state.key()], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            all.collect()
        };
        let all = read().map_err(|e| broken(&e))?.into_iter();
        let known = |(clip, service, place): (String, String, _)| {
            Some((clip, Service::from_key(&service)?, place))
        };
        all.map(|one| known(one).ok_or(api::Error::Server)).collect()
    }

    /// The posts whose result is still open, by clip.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn open_posts(&self) -> Result<Vec<(String, Service)>, api::Error> {
        let mut open = self.in_state(State::Publishing)?;
        open.extend(self.in_state(State::Unknown)?);
        let mut open: Vec<_> = open.into_iter().map(|(clip, service, _)| (clip, service)).collect();
        open.sort_unstable();
        Ok(open)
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
        let early = store.looked(of(&one), "a", false, Duration::from_mins(30));
        assert_eq!(early, Err(api::Error::State(Refusal::TooEarly)));
        store.looked(of(&one), "a", false, Duration::ZERO).unwrap();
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
        store.keep(of(&one), "17890").unwrap();
        drop(store);
        let store = Store::open(&folder.path().join("data")).unwrap();
        let lost = store.recover().unwrap();
        assert_eq!((lost.len(), &*lost[0].clip, &*lost[0].place), (1, "klip", "17890"));
        let row = store.post(of(&one)).unwrap();
        assert_eq!((row.state, &row.text), (State::Unknown, &one));
        let wait = row.wait(Duration::from_mins(30));
        assert!((1790..=1800).contains(&wait), "{wait}");
        // The address of an upload is not for the audit.
        let audit = store.audit("klip", Service::Instagram).unwrap();
        assert!(!format!("{audit:?}").contains("17890"));

        // The one that ended comes late with its result, and the service says something else.
        let late = store.finish(of(&one), Err(failure(true)));
        assert_eq!(late, Err(api::Error::State(Refusal::NothingToConfirm)));
        let done = Done { link: None, note: None, answer: "PUBLISHED".into() };
        assert_eq!(store.settle(of(&one), Ok(done)).unwrap().state, State::Published);
        assert!(store.take_back(of(&one), "a").is_err(), "the service said it");
    }

    #[test]
    fn a_mistake_can_be_taken_back() {
        let (_folder, store) = store();
        let one = text("a");
        store.press(of(&one), "a", &one).unwrap();
        store.keep(of(&one), "17890").unwrap();
        store.finish(of(&one), Err(failure(false))).unwrap();
        let there = store.looked(of(&one), "a", true, Duration::from_mins(30)).unwrap();
        assert_eq!((there.state, there.by_hand), (State::Published, true));
        let back = store.take_back(of(&one), "a").unwrap();
        assert_eq!((back.state, back.place.as_deref()), (State::Unknown, Some("17890")));
        // The time runs from the press, not from the mistake.
        assert_eq!(back.since, there.since);
        assert!(store.take_back(of(&one), "a").is_err());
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
        store.press(of(&one), "a", &one).unwrap();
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
}
