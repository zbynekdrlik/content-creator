use cc_core::api::{self, Note, SendNote};
use cc_core::{NoteRefusal, NoteState};
use rusqlite::{Connection, OptionalExtension as _, Row, ToSql, TransactionBehavior, params};

use super::{Store, broken};

fn note(row: &Row) -> rusqlite::Result<Note> {
    let state: String = row.get("state")?;
    let state = NoteState::from_key(&state)
        .ok_or_else(|| rusqlite::Error::InvalidColumnType(0, state, rusqlite::types::Type::Text))?;
    Ok(Note {
        id: row.get("id")?,
        clip: row.get("clip")?,
        state,
        seconds: row.get("seconds")?,
        text: row.get("text")?,
        who: row.get("who")?,
        when: row.get("sent")?,
        fingerprint: row.get("fingerprint")?,
        answer: row.get("answer")?,
        key: row.get("key")?,
    })
}

/// `which` is the rest of the question in SQL.
fn read(db: &Connection, which: &str, with: &[&dyn ToSql]) -> rusqlite::Result<Vec<Note>> {
    db.prepare_cached(&format!("SELECT * FROM notes {which}"))?.query_map(with, note)?.collect()
}

fn one(db: &Connection, id: i64) -> rusqlite::Result<Option<Note>> {
    db.prepare_cached("SELECT * FROM notes WHERE id = ?")?.query_row([id], note).optional()
}

impl Store {
    /// Of one clip, the newest first.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn notes(&self, clip: &str) -> Result<Vec<Note>, api::Error> {
        read(&self.db(), "WHERE clip = ? ORDER BY id DESC", &[&clip]).map_err(|e| broken(&e))
    }

    /// Of all clips, the oldest first.
    ///
    /// # Errors
    /// When the database is broken.
    pub fn open_notes(&self) -> Result<Vec<Note>, api::Error> {
        read(&self.db(), "WHERE state <> 'done' ORDER BY id", &[]).map_err(|e| broken(&e))
    }

    /// The same note sent once more is kept once.
    ///
    /// # Errors
    /// When the database is broken, or the key belongs to another note.
    pub fn send_note(&self, clip: &str, who: &str, new: &SendNote) -> Result<(), api::Error> {
        let SendNote { key, text, seconds, fingerprint } = new;
        let db = self.db();
        let added = db.execute(
            "INSERT INTO notes (key, clip, fingerprint, seconds, text, who)
             VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (key) DO NOTHING",
            params![key, clip, fingerprint, seconds, text, who],
        );
        if added.map_err(|e| broken(&e))? == 1 {
            tracing::info!(who, clip, id = db.last_insert_rowid(), "a note");
            return Ok(());
        }
        let kept = read(&db, "WHERE key = ?", &[key]).map_err(|e| broken(&e))?;
        let is_same = |old: &Note| (&*old.clip, &old.text, &old.seconds) == (clip, text, seconds);
        if kept.iter().any(is_same) {
            return Ok(());
        }
        // Silence here would lose what the person wrote.
        tracing::error!(who, clip, "two different notes with the same key");
        Err(api::Error::Server)
    }

    /// # Errors
    /// When it is not there or somebody has begun with it.
    pub fn take_note(&self, id: i64) -> Result<Note, api::Error> {
        self.step(id, NoteState::take, None)
    }

    /// # Errors
    /// When it is not there or has an answer.
    pub fn answer_note(&self, id: i64, answer: &str) -> Result<Note, api::Error> {
        self.step(id, NoteState::answer, Some(answer))
    }

    /// Reads, decides and writes with nobody in between.
    fn step(
        &self,
        id: i64,
        next: impl FnOnce(NoteState) -> Result<NoteState, NoteRefusal>,
        answer: Option<&str>,
    ) -> Result<Note, api::Error> {
        let mut db = self.db();
        let step = db.transaction_with_behavior(TransactionBehavior::Immediate);
        let step = step.map_err(|e| broken(&e))?;
        let mut note = one(&step, id)
            .map_err(|e| broken(&e))?
            .ok_or(api::Error::Note(NoteRefusal::NoSuchNote))?;
        note.state = next(note.state).map_err(api::Error::Note)?;
        note.answer = answer.map(Into::into);
        let when = if note.state == NoteState::Taken { "taken" } else { "done" };
        let written = step.execute(
            &format!(
                "UPDATE notes SET state = ?, answer = ?,
                     {when} = strftime('%Y-%m-%dT%H:%M:%SZ', 'now') WHERE id = ?"
            ),
            params![note.state.key(), note.answer, id],
        );
        written.and_then(|_| step.commit()).map_err(|e| broken(&e))?;
        tracing::info!(id, clip = note.clip, state = note.state.key(), "a note");
        Ok(note)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(key: &str, text: &str) -> SendNote {
        let fingerprint = Some("abc".into());
        SendNote { key: key.into(), text: text.into(), seconds: Some(23), fingerprint }
    }

    fn store() -> (tempfile::TempDir, Store) {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("data")).unwrap();
        (folder, store)
    }

    #[test]
    fn a_note_goes_from_sent_to_done() {
        let (folder, store) = store();
        store.send_note("klip", "a", &new("key-0001", "Menšie titulky")).unwrap();
        let sent = store.open_notes().unwrap().remove(0);
        assert_eq!((sent.state, &*sent.text, &*sent.who), (NoteState::Sent, "Menšie titulky", "a"));
        assert_eq!((sent.seconds, sent.fingerprint.as_deref()), (Some(23), Some("abc")));
        assert_eq!(store.take_note(sent.id).unwrap().state, NoteState::Taken);
        let taken = Err(api::Error::Note(NoteRefusal::AlreadyTaken));
        assert_eq!(store.take_note(sent.id), taken);
        drop(store);

        let store = Store::open(&folder.path().join("data")).unwrap();
        assert_eq!(store.open_notes().unwrap()[0].state, NoteState::Taken);
        store.answer_note(sent.id, "Zmenšené").unwrap();
        assert_eq!(store.open_notes().unwrap(), []);
        let done = store.notes("klip").unwrap().remove(0);
        assert_eq!((done.state, done.answer.as_deref()), (NoteState::Done, Some("Zmenšené")));
        let refused = Err(api::Error::Note(NoteRefusal::AlreadyDone));
        assert_eq!(store.answer_note(sent.id, "x"), refused);
        assert_eq!(store.take_note(99), Err(api::Error::Note(NoteRefusal::NoSuchNote)));
    }

    #[test]
    fn the_same_note_is_kept_once_and_no_other_one_is_lost() {
        let (_folder, store) = store();
        let one = new("key-0001", "a");
        for _ in 0..3 {
            store.send_note("klip", "a", &one).unwrap();
        }
        assert_eq!(store.notes("klip").unwrap().len(), 1);
        // Also when somebody is at work on it.
        store.take_note(1).unwrap();
        store.send_note("klip", "a", &one).unwrap();
        assert_eq!(store.notes("klip").unwrap()[0].state, NoteState::Taken);
        let other = store.send_note("klip", "a", &new("key-0001", "b"));
        assert_eq!(other, Err(api::Error::Server));
        store.send_note("klip", "a", &new("key-0002", "a")).unwrap();
        assert_eq!(store.notes("klip").unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(store.notes("iny").unwrap(), []);
        assert!(store.send_note("klip", "a", &new("", "a")).is_err());
    }
}
