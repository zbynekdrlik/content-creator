//! The plans. One waits until its time, and then it is used once: it is taken and the attempt is made
//! in the same transaction.

use cc_core::api::Visibility;
use cc_core::plan::{PlanState, is_too_late};
use cc_core::{Refusal, Service, Text, api};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension as _, Row as Line, TransactionBehavior, params};

use super::{
    A_DAY, About, Of, Row, Store, all_notes_seen, begin_attempt, broken, not_too_many, read,
};

/// What a person has planned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub number: i64,
    pub clip: String,
    pub service: Service,
    pub at: Timestamp,
    pub who: String,
    pub fingerprint: String,
    pub text: Text,
    pub visibility: Visibility,
    after_note: i64,
    /// A person has written what to change since the plan was made, and it is not answered yet.
    pub has_new_note: bool,
    pub state: PlanState,
    pub why: Option<String>,
    pub ended: Option<Timestamp>,
    pub attempt: Option<i64>,
}

/// What the person had before their eyes: nothing else goes out.
#[derive(Clone, Copy)]
pub struct Seen<'a> {
    pub text: &'a Text,
    pub fingerprint: &'a str,
    pub visibility: Visibility,
    /// The id of the newest note on the page.
    pub note: i64,
}

const COLUMNS: &str =
    "number, clip, service, at, who, fingerprint, title, text, state, why, ended, attempt, visibility,
     after_note, EXISTS (SELECT 1 FROM notes WHERE notes.clip = plans.clip
                         AND notes.id > plans.after_note AND notes.state <> 'done')";

const SEEN_BY: [(&str, Visibility); 3] = [
    ("public", Visibility::Public),
    ("unlisted", Visibility::Unlisted),
    ("private", Visibility::Private),
];

fn wrong(at: usize, what: impl std::fmt::Display) -> rusqlite::Error {
    let error = format!("not to be understood: {what}").into();
    rusqlite::Error::FromSqlConversionFailure(at, rusqlite::types::Type::Null, error)
}

fn time(line: &Line, at: usize) -> rusqlite::Result<Option<Timestamp>> {
    let seconds: Option<i64> = line.get(at)?;
    seconds.map(|s| Timestamp::from_second(s).map_err(|e| wrong(at, e))).transpose()
}

fn visibility(line: &Line, at: usize) -> rusqlite::Result<Visibility> {
    let key: String = line.get(at)?;
    let known = SEEN_BY.iter().find(|(one, _)| *one == key);
    known.map(|(_, visibility)| *visibility).ok_or_else(|| wrong(at, key))
}

fn plan(line: &Line) -> rusqlite::Result<Plan> {
    let (service, state): (String, String) = (line.get(2)?, line.get(8)?);
    Ok(Plan {
        number: line.get(0)?,
        clip: line.get(1)?,
        service: Service::from_key(&service).ok_or_else(|| wrong(2, service))?,
        at: time(line, 3)?.ok_or_else(|| wrong(3, "no time"))?,
        who: line.get(4)?,
        fingerprint: line.get(5)?,
        text: Text { title: line.get(6)?, text: line.get(7)? },
        state: PlanState::from_key(&state).ok_or_else(|| wrong(8, state))?,
        why: line.get(9)?,
        ended: time(line, 10)?,
        attempt: line.get(11)?,
        visibility: visibility(line, 12)?,
        after_note: line.get(13)?,
        has_new_note: line.get(14)?,
    })
}

fn last(db: &Connection, clip: &str, service: Service) -> rusqlite::Result<Option<Plan>> {
    db.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM plans WHERE clip = ? AND service = ? AND state <> 'cancelled'"
    ))?
    .query_row(params![clip, service.key()], plan)
    .optional()
}

fn waiting(db: &Connection, clip: &str, service: Service) -> rusqlite::Result<Option<Plan>> {
    Ok(last(db, clip, service)?.filter(|plan| plan.state == PlanState::Waiting))
}

/// While a plan waits, neither its text is changed nor the clip published by hand.
pub(super) fn is_free(db: &Connection, of: Of) -> Result<(), api::Error> {
    match waiting(db, of.clip, of.service).map_err(|e| broken(&e))? {
        None => Ok(()),
        Some(_) => Err(api::Error::State(Refusal::Planned)),
    }
}

/// The plan with this number, as long as it waits. Otherwise what is true instead.
fn wanted(db: &Connection, of: Of, number: i64) -> Result<Plan, api::Error> {
    let found = waiting(db, of.clip, of.service).map_err(|e| broken(&e))?;
    if let Some(plan) = found {
        let is_it = plan.number == number;
        return if is_it { Ok(plan) } else { Err(api::Error::State(Refusal::OldPlan)) };
    }
    // Its time may have come a moment ago.
    let row = read(db, of).map_err(|e| broken(&e))?;
    row.state.edit().map_err(api::Error::State)?;
    Err(api::Error::State(Refusal::OldPlan))
}

/// Puts a plan in the place of the last one and says its number.
fn put(db: &Connection, plan: &Plan) -> rusqlite::Result<i64> {
    let Plan { clip, service, at, who, fingerprint, text, after_note, .. } = plan;
    let visibility = SEEN_BY.iter().find(|(_, one)| *one == plan.visibility).map(|(key, _)| *key);
    db.execute(
        "INSERT OR REPLACE INTO plans
             (clip, service, at, who, fingerprint, title, text, visibility, after_note)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![
            clip,
            service.key(),
            at.as_second(),
            who,
            fingerprint,
            text.title,
            text.text,
            visibility,
            after_note
        ],
    )?;
    Ok(db.last_insert_rowid())
}

/// The plan does not wait any more.
fn end(
    db: &Connection,
    plan: &Plan,
    state: &str,
    why: Option<&str>,
    attempt: i64,
    now: Timestamp,
) -> rusqlite::Result<()> {
    let ended = db.execute(
        "UPDATE plans SET state = ?, why = ?, ended = ?, attempt = ?
         WHERE number = ? AND state = 'waiting'",
        params![state, why, now.as_second(), attempt, plan.number],
    )?;
    if ended == 1 { Ok(()) } else { Err(rusqlite::Error::StatementChangedRows(ended)) }
}

/// The time and the video of the plan stand in the place of an answer.
fn audit(
    db: &Connection,
    plan: &Plan,
    who: &str,
    what: &str,
    why: Option<&str>,
) -> rusqlite::Result<()> {
    let Plan { clip, service, at, fingerprint, text, .. } = plan;
    let why = why.map(|why| format!("; {why}")).unwrap_or_default();
    db.execute(
        "INSERT INTO audit (who, clip, service, what, title, text, answer)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![
            who,
            clip,
            service.key(),
            what,
            text.title,
            text.text,
            format!("for {at}, video {fingerprint}{why}")
        ],
    )?;
    tracing::info!(who, clip, service = service.key(), what, %at, why, "a plan");
    Ok(())
}

impl Store {
    /// Reads, decides and writes with nobody in between.
    fn plans<T>(
        &self,
        work: impl FnOnce(&Connection) -> Result<T, api::Error>,
    ) -> Result<T, api::Error> {
        let mut db = self.db();
        let step = db.transaction_with_behavior(TransactionBehavior::Immediate);
        let step = step.map_err(|e| broken(&e))?;
        let done = work(&step)?;
        step.commit().map_err(|e| broken(&e))?;
        Ok(done)
    }

    /// Only for a person at the page.
    ///
    /// # Errors
    /// When the clip cannot be pressed, waits already, its text is not the one that was seen, or there
    /// is a note that was not.
    pub fn make_plan(
        &self,
        of: Of,
        who: &str,
        Seen { text: seen, fingerprint, visibility, note }: Seen,
        at: Timestamp,
    ) -> Result<(), api::Error> {
        let mut new = Plan {
            number: 0,
            clip: of.clip.into(),
            service: of.service,
            at,
            who: who.into(),
            fingerprint: fingerprint.into(),
            text: seen.clone(),
            visibility,
            after_note: 0,
            has_new_note: false,
            state: PlanState::Waiting,
            why: None,
            ended: None,
            attempt: None,
        };
        self.plans(|db| {
            is_free(db, of)?;
            all_notes_seen(db, of.clip, note)?;
            // Nobody has seen a note that is not written yet.
            let last = "SELECT ifnull(max(id), 0) FROM notes WHERE clip = ?";
            let last: rusqlite::Result<i64> = db.query_row(last, [of.clip], |row| row.get(0));
            new.after_note = last.map_err(|e| broken(&e))?.min(note);
            // Nothing of the post is written: that is for the attempt.
            begin_attempt(&mut read(db, of).map_err(|e| broken(&e))?, seen)?;
            put(db, &new)
                .and_then(|_| audit(db, &new, who, "plan: made", None))
                .map_err(|e| broken(&e))
        })
    }

    /// Another time for the same video and text. A note that stops the plan still does.
    ///
    /// # Errors
    /// When this plan does not wait any more, or there is a note that the person has not seen.
    pub fn move_plan(
        &self,
        of: Of,
        who: &str,
        number: i64,
        at: Timestamp,
        seen_note: i64,
    ) -> Result<(), api::Error> {
        self.plans(|db| {
            let new = Plan { at, who: who.into(), ..wanted(db, of, number)? };
            all_notes_seen(db, of.clip, seen_note)?;
            put(db, &new)
                .and_then(|_| audit(db, &new, who, "plan: moved", None))
                .map_err(|e| broken(&e))
        })
    }

    /// # Errors
    /// When this plan does not wait any more.
    pub fn cancel_plan(
        &self,
        of: Of,
        who: &str,
        number: i64,
        now: Timestamp,
    ) -> Result<(), api::Error> {
        self.plans(|db| {
            let plan = wanted(db, of, number)?;
            let attempt = read(db, of).map_err(|e| broken(&e))?.attempt;
            end(db, &plan, "cancelled", None, attempt, now)
                .and_then(|()| audit(db, &plan, who, "plan: cancelled", None))
                .map_err(|e| broken(&e))
        })
    }

    /// Uses the plan up and begins its attempt, both or neither. Whoever gets `Ok` here has to publish
    /// the text of the answer, as after [`Store::press`], and nobody else gets one.
    ///
    /// # Errors
    /// When it does not wait any more, its time is not now, or the clip is not as it was seen.
    pub fn take_plan(&self, of: Of, number: i64, now: Timestamp) -> Result<Row, api::Error> {
        let plan = self.plans(|db| wanted(db, of, number))?;
        self.change(of, About::Press, &plan.who, "pressed", |row, db| {
            // Once more: between the two somebody may have cancelled it.
            let plan = wanted(db, of, number)?;
            if now < plan.at || is_too_late(plan.at, now) {
                return Err(api::Error::State(Refusal::OldPlan));
            }
            if plan.has_new_note {
                return Err(api::Error::State(Refusal::OpenNote));
            }
            begin_attempt(row, &plan.text)?;
            not_too_many(db, of.service, self.most_a_day)?;
            end(db, &plan, "begun", None, row.attempt + 1, now)
                .and_then(|()| audit(db, &plan, "server", "plan: begun", None))
                .map_err(|e| broken(&e))
        })
    }

    /// Nothing goes out by this plan.
    ///
    /// # Errors
    /// When it does not wait any more.
    pub fn miss_plan(
        &self,
        of: Of,
        number: i64,
        why: &str,
        now: Timestamp,
    ) -> Result<(), api::Error> {
        self.plans(|db| {
            let plan = wanted(db, of, number)?;
            let attempt = read(db, of).map_err(|e| broken(&e))?.attempt;
            end(db, &plan, "missed", Some(why), attempt, now)
                .and_then(|()| audit(db, &plan, "server", "plan: not out", Some(why)))
                .map_err(|e| broken(&e))
        })
    }

    /// The last plan, unless it was cancelled.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn plan(&self, clip: &str, service: Service) -> Result<Option<Plan>, api::Error> {
        last(&self.db(), clip, service).map_err(|e| broken(&e))
    }

    /// All that wait, the earliest first.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn waiting_plans(&self) -> Result<Vec<Plan>, api::Error> {
        self.some_plans("state = 'waiting'")
    }

    /// The plans to be seen also without the folder of the clip: those that wait, and for a day those
    /// by which nothing went out.
    pub(super) fn open_plans(&self, now: Timestamp) -> Result<Vec<(String, Service)>, api::Error> {
        let mut all = self.waiting_plans()?;
        let missed = self.some_plans("state = 'missed'")?.into_iter();
        let is_young = |plan: &Plan| {
            plan.ended.is_some_and(|ended| now.as_second() - ended.as_second() < A_DAY)
        };
        all.extend(missed.filter(is_young));
        Ok(all.into_iter().map(|plan| (plan.clip, plan.service)).collect())
    }

    /// Those of which `which` is true, a condition in SQL.
    fn some_plans(&self, which: &'static str) -> Result<Vec<Plan>, api::Error> {
        let read = || -> rusqlite::Result<Vec<Plan>> {
            let db = self.db();
            let mut all = db.prepare_cached(&format!(
                "SELECT {COLUMNS} FROM plans WHERE {which} ORDER BY at, number"
            ))?;
            all.query_map([], plan)?.collect()
        };
        read().map_err(|e| broken(&e))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use cc_core::State;

    use super::super::Attempt;
    use super::*;

    const AT: i64 = 1_800_000_000;

    fn at(seconds: i64) -> Timestamp {
        Timestamp::from_second(AT + seconds).unwrap()
    }

    fn seen(text: &Text) -> Seen<'_> {
        Seen { text, fingerprint: "f", visibility: Visibility::Public, note: 0 }
    }

    fn text(text: &str) -> Text {
        Text { title: String::new(), text: text.into() }
    }

    fn of(proposal: &Text) -> Of<'_> {
        Of { clip: "klip", service: Service::Instagram, proposal }
    }

    /// With a plan of Jana for the moment 0.
    fn planned() -> (tempfile::TempDir, Store, Text, i64) {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        let one = text("a");
        store.make_plan(of(&one), "Jana", seen(&one), at(0)).unwrap();
        let number = store.waiting_plans().unwrap()[0].number;
        (folder, store, one, number)
    }

    fn what(store: &Store) -> Vec<(String, String)> {
        let all = store.audit("klip", Service::Instagram).unwrap();
        all.into_iter().map(|line| (line.who, line.what)).collect()
    }

    fn told(all: &[(&str, &str)]) -> Vec<(String, String)> {
        all.iter().map(|(who, what)| ((*who).into(), (*what).into())).collect()
    }

    const OLD: api::Error = api::Error::State(Refusal::OldPlan);
    const PLANNED: api::Error = api::Error::State(Refusal::Planned);
    const ON_ITS_WAY: api::Error = api::Error::State(Refusal::AlreadyPublishing);

    #[test]
    fn of_many_that_take_a_plan_one_gets_it() {
        let (_folder, store, one, number) = planned();
        let good = std::thread::scope(|scope| {
            let take = || store.take_plan(of(&one), number, at(1)).is_ok();
            let all: Vec<_> = (0..16).map(|_| scope.spawn(take)).collect();
            all.into_iter().map(|t| t.join().unwrap()).filter(|good| *good).count()
        });
        assert_eq!(good, 1);
        let row = store.post(of(&one)).unwrap();
        assert_eq!((row.state, row.attempt, &row.text), (State::Publishing, 1, &one));
        let told = told(&[("Jana", "plan: made"), ("server", "plan: begun"), ("Jana", "pressed")]);
        assert_eq!(what(&store), told);
    }

    #[test]
    fn a_plan_is_either_taken_or_cancelled_or_moved() {
        for _ in 0..50 {
            let (_folder, store, one, number) = planned();
            let good = AtomicUsize::new(0);
            let count = |is_good: bool| good.fetch_add(is_good.into(), Ordering::Relaxed);
            std::thread::scope(|scope| {
                scope.spawn(|| count(store.take_plan(of(&one), number, at(1)).is_ok()));
                scope.spawn(|| count(store.cancel_plan(of(&one), "Eva", number, at(1)).is_ok()));
                scope.spawn(|| count(store.move_plan(of(&one), "Eva", number, at(60), 0).is_ok()));
            });
            assert_eq!(good.into_inner(), 1);
        }
    }

    #[test]
    fn after_the_attempt_has_begun_the_truth_is_told() {
        let (_folder, store, one, number) = planned();
        store.take_plan(of(&one), number, at(0)).unwrap();
        assert_eq!(store.cancel_plan(of(&one), "Jana", number, at(1)), Err(ON_ITS_WAY));
        assert_eq!(store.move_plan(of(&one), "Jana", number, at(60), 0), Err(ON_ITS_WAY));
        assert_eq!(store.miss_plan(of(&one), number, "x", at(1)), Err(ON_ITS_WAY));
    }

    /// The server ends between the attempt and the first byte.
    #[test]
    fn a_plan_that_was_taken_before_a_crash_is_unknown_and_not_taken_again() {
        let (folder, store, one, number) = planned();
        store.take_plan(of(&one), number, at(0)).unwrap();
        drop(store);
        let store = Store::open(folder.path()).unwrap();
        let first = Attempt { clip: "klip".into(), service: Service::Instagram, number: 1 };
        assert_eq!(store.recover().unwrap(), [first]);
        assert_eq!(store.waiting_plans().unwrap(), []);
        let look = Err(api::Error::State(Refusal::LookFirst));
        assert_eq!(store.take_plan(of(&one), number, at(1)), look);
        assert_eq!(
            store
                .make_plan(of(&one), "Jana", seen(&one), at(60))
                .map(|()| store.post(of(&one)).unwrap()),
            look
        );
    }

    #[test]
    fn neither_early_nor_too_late() {
        let (_folder, store, one, number) = planned();
        for wrong in [-1, 2 * 60 * 60 + 1] {
            assert_eq!(store.take_plan(of(&one), number, at(wrong)), Err(OLD));
        }
        // Nothing was used up by that.
        assert_eq!(store.post(of(&one)).unwrap(), Row { text: one.clone(), ..Row::default() });
        assert!(store.take_plan(of(&one), number, at(2 * 60 * 60)).is_ok());
    }

    #[test]
    fn while_a_plan_waits_nothing_else_happens_to_the_clip() {
        let (_folder, store, one, number) = planned();
        assert_eq!(store.save(of(&one), "a", &one, text("b")), Err(PLANNED));
        assert_eq!(store.press(of(&one), "a", &one, 0), Err(PLANNED));
        assert_eq!(store.make_plan(of(&one), "a", seen(&one), at(9)), Err(PLANNED));
        // Another service has nothing to do with it.
        let youtube = Of { service: Service::Youtube, ..of(&one) };
        assert!(store.press(youtube, "a", &one, 0).is_ok());
        store.cancel_plan(of(&one), "Eva", number, at(-1)).unwrap();
        assert_eq!(store.plan("klip", Service::Instagram), Ok(None));
        assert_eq!(store.cancel_plan(of(&one), "Eva", number, at(-1)), Err(OLD));
        assert_eq!(store.take_plan(of(&one), number, at(0)), Err(OLD));
        assert!(store.press(of(&one), "a", &one, 0).is_ok());
    }

    #[test]
    fn a_moved_plan_is_another_one() {
        let (_folder, store, one, number) = planned();
        store.move_plan(of(&one), "Eva", number, at(60), 0).unwrap();
        for old in [
            store.move_plan(of(&one), "a", number, at(70), 0),
            store.cancel_plan(of(&one), "a", number, at(0)),
            store.miss_plan(of(&one), number, "x", at(0)),
        ] {
            assert_eq!(old, Err(OLD));
        }
        assert_eq!(store.take_plan(of(&one), number, at(60)), Err(OLD));
        let all = store.waiting_plans().unwrap();
        assert_eq!((all.len(), &*all[0].who, all[0].at, &all[0].text), (1, "Eva", at(60), &one));
        // The number of one that was cancelled does not come back.
        store.cancel_plan(of(&one), "Eva", all[0].number, at(0)).unwrap();
        store.make_plan(of(&one), "Eva", seen(&one), at(60)).unwrap();
        assert!(store.waiting_plans().unwrap()[0].number > all[0].number);
        let last = ("Eva", "plan: made");
        let lines =
            [("Jana", "plan: made"), ("Eva", "plan: moved"), ("Eva", "plan: cancelled"), last];
        assert_eq!(what(&store), told(&lines));
        let audit = store.audit("klip", Service::Instagram).unwrap();
        assert!(audit[1].answer.as_ref().unwrap().contains(&at(60).to_string()));
    }

    /// The note comes after the last look at it and before the taking.
    #[test]
    fn a_plan_is_not_taken_over_a_newer_note() {
        let (_folder, store, one, number) = planned();
        let note = |key: &str| cc_core::api::SendNote {
            key: key.into(),
            text: "Menšie titulky".into(),
            seconds: None,
            fingerprint: None,
        };
        store.send_note("iny", "a", &note("key-0001")).unwrap();
        store.send_note("klip", "a", &note("key-0002")).unwrap();
        assert_eq!(
            store.take_plan(of(&one), number, at(0)),
            Err(api::Error::State(Refusal::OpenNote))
        );
        assert_eq!(store.post(of(&one)).unwrap().attempt, 0);
        store.answer_note(2, "Hotovo.").unwrap();
        assert!(store.take_plan(of(&one), number, at(0)).is_ok());
    }

    #[test]
    fn another_text_does_not_go_out() {
        let (_folder, store, one, number) = planned();
        // Nobody has saved, and `clip.json` proposes something new.
        let two = text("b");
        assert_eq!(store.take_plan(of(&two), number, at(0)), Err(api::Error::Changed));
        store.miss_plan(of(&two), number, "Text sa zmenil.", at(0)).unwrap();
        let plan = store.plan("klip", Service::Instagram).unwrap().unwrap();
        assert_eq!((plan.state, plan.why.as_deref()), (PlanState::Missed, Some("Text sa zmenil.")));
        assert_eq!(store.waiting_plans().unwrap(), []);
        assert!(store.make_plan(of(&two), "Jana", seen(&two), at(60)).is_ok());
        assert_eq!(store.make_plan(of(&one), "Jana", seen(&one), at(60)), Err(PLANNED));
    }
}
