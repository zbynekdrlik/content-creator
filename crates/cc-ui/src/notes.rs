//! The box under the video, where a person writes what to change, and what has come of it.

use cc_core::api::{Note, SendNote};
use cc_core::{NoteState, moment, note_problem};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::{Deserialize, Serialize};

use crate::{Told, server, words};

/// A note in the hands of a person. It is kept in the browser until the server has it, because on a
/// bad connection the page may have to be loaded again.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Draft {
    text: String,
    /// A place in the video, and the fingerprint of that video.
    place: Option<(u32, Option<String>)>,
    /// What was sent last. Nobody knows whether it has arrived, so the same words go with the same
    /// key again.
    tried: Option<SendNote>,
}

impl Draft {
    fn is_like(&self, sent: &SendNote) -> bool {
        self.text == sent.text && self.place.as_ref().map(|place| place.0) == sent.seconds
    }

    /// What goes out: once more the same, or a new note about the video that is watched.
    fn to_send(&self, watched: Option<String>, new_key: impl FnOnce() -> String) -> SendNote {
        if let Some(tried) = self.tried.as_ref().filter(|tried| self.is_like(tried)) {
            return tried.clone();
        }
        let (seconds, fingerprint) = match self.place.clone() {
            Some((seconds, of)) => (Some(seconds), of),
            None => (None, watched),
        };
        SendNote { key: new_key(), text: self.text.clone(), seconds, fingerprint }
    }

    /// Whether the note that was sent last is among these, and nothing was changed since.
    fn has_arrived(&self, notes: &[Note]) -> bool {
        self.tried.as_ref().is_some_and(|tried| {
            self.is_like(tried) && notes.iter().any(|note| note.key == tried.key)
        })
    }
}

fn kept_as(slug: &str) -> String {
    format!("note:{slug}")
}

fn kept(slug: &str) -> Option<Draft> {
    let kept = window().local_storage().ok()??.get_item(&kept_as(slug)).ok()??;
    serde_json::from_str(&kept).ok()
}

fn keep(slug: &str, draft: &Draft) {
    let Ok(Some(storage)) = window().local_storage() else { return };
    // Without a place to keep it the note is still in the box.
    let _ = if *draft == Draft::default() {
        storage.remove_item(&kept_as(slug))
    } else {
        serde_json::to_string(draft).map_or(Ok(()), |text| storage.set_item(&kept_as(slug), &text))
    };
}

/// Only has to differ from every other one.
pub fn new_key() -> String {
    let part = || (js_sys::Math::random() * f64::from(u32::MAX)) as u32;
    format!("{:x}-{:08x}{:08x}", js_sys::Date::now() as u64, part(), part())
}

#[component]
pub fn Notes(
    slug: String,
    notes: Memo<Vec<Note>>,
    is_gone: Memo<bool>,
    /// The fingerprint of the video that the person watches.
    watched: RwSignal<Option<String>>,
    /// And of the one that lies on the server.
    newest: Memo<Option<String>>,
    /// Where the video stands, in seconds.
    stands: RwSignal<u32>,
) -> impl IntoView {
    let told = expect_context::<Told>();
    let slug = StoredValue::new(slug);
    let draft = RwSignal::new(slug.with_value(|slug| kept(slug)).unwrap_or_default());
    Effect::new(move |_| draft.with(|draft| slug.with_value(|slug| keep(slug, draft))));
    let is_busy = RwSignal::new(false);
    let trouble = RwSignal::new(None::<String>);
    let empty = move || {
        draft.set(Draft::default());
        trouble.set(None);
    };
    // The answer was lost and the note was not.
    Effect::new(move |_| {
        if notes.with(|notes| draft.with(|draft| draft.has_arrived(notes))) {
            empty();
        }
    });
    let problem = Memo::new(move |_| draft.with(|draft| note_problem(&draft.text)));

    let send = move |_| {
        if is_busy.try_update(|busy| std::mem::replace(busy, true)).unwrap_or(true) {
            return;
        }
        trouble.set(None);
        let note = draft.with_untracked(|draft| draft.to_send(watched.get_untracked(), new_key));
        draft.update(|draft| draft.tried = Some(note.clone()));
        spawn_local(async move {
            match server::send_note(&slug.get_value(), &note).await {
                Ok(clip) => {
                    // When the page knows the note already, the answer may be the older of the two.
                    if notes.with_untracked(|notes| notes.iter().all(|one| one.key != note.key)) {
                        told.put(clip);
                    }
                    empty();
                    told.load().await;
                }
                Err(why) => {
                    // The page may have found the note at the server before this answer came.
                    if draft.with_untracked(|draft| draft.tried.as_ref() == Some(&note)) {
                        trouble.set(Some(words::not_sent(why)));
                    }
                    spawn_local(told.load());
                }
            }
            is_busy.set(false);
        });
    };

    let place = move || {
        let seconds = draft.with(|draft| draft.place.as_ref().map(|place| place.0));
        match seconds {
            Some(seconds) => view! {
                <p>{format!("Čas vo videu: {}", moment(seconds))}</p>
                <button
                    type="button"
                    class="ws-key"
                    disabled=is_busy
                    on:click=move |_| draft.update(|draft| draft.place = None)
                >
                    "Zrušiť čas"
                </button>
            }
            .into_any(),
            None => view! {
                <button
                    type="button"
                    class="ws-key"
                    disabled=is_busy
                    on:click=move |_| {
                        let place = (stands.get_untracked(), watched.get_untracked());
                        draft.update(|draft| draft.place = Some(place));
                    }
                >
                    {move || format!("Pridať čas z videa ({})", moment(stands.get()))}
                </button>
            }
            .into_any(),
        }
    };
    let list = move || {
        let notes = notes.get().into_iter().map(|note| view! { <li><Line note newest /></li> });
        notes.collect_view()
    };

    view! {
        <Show when=move || !is_gone.get() || !notes.with(Vec::is_empty)>
            <section class="card notes" aria-label="Pripomienky">
                <Show when=move || !is_gone.get()>
                    <label for="note">"Čo treba zmeniť?"</label>
                    <textarea
                        id="note"
                        rows="3"
                        placeholder="Napríklad: titulky sú príliš malé."
                        prop:value=move || draft.with(|draft| draft.text.clone())
                        on:input:target=move |event| {
                            draft.update(|draft| draft.text = event.target().value());
                        }
                        readonly=is_busy
                    ></textarea>
                    {move || {
                        let is_empty = draft.with(|draft| draft.text.is_empty());
                        let words = problem.get().filter(|_| !is_empty);
                        words.map(|words| view! { <p class="problem">{words}</p> })
                    }}
                    {place}
                    <button
                        type="button"
                        class="ws-key main"
                        disabled=move || is_busy.get() || problem.with(Option::is_some)
                        on:click=send
                    >
                        {move || if is_busy.get() { "Odosiela sa…" } else { "Poslať pripomienku" }}
                    </button>
                    {move || {
                        trouble.get().map(|words| view! { <p class="problem" role="alert">{words}</p> })
                    }}
                </Show>
                <Show when=move || !notes.with(Vec::is_empty)>
                    <ul>{list}</ul>
                </Show>
            </section>
        </Show>
    }
}

/// One note with its state and its answer.
#[component]
fn Line(note: Note, newest: Memo<Option<String>>) -> impl IntoView {
    let of = note.fingerprint;
    let is_older = move || newest.with(|new| new.is_some() && of.is_some() && *new != of);
    let when = js_sys::Date::new(&note.when.into());
    let when =
        words::when(when.get_date(), when.get_month() + 1, when.get_hours(), when.get_minutes());
    view! {
        <p class="state">
            <span class=format!("label {}", note.state.key())>{words::note(note.state)}</span>
            {note.seconds.map(|seconds| view! { <span class="quiet">{format!("Čas vo videu: {}", moment(seconds))}</span> })}
        </p>
        <p class="said">{note.text}</p>
        <p class="quiet">{format!("{}, {when}", note.who)}</p>
        {note.answer.map(|answer| view! { <p class="said answer"><strong>"Odpoveď: "</strong>{answer}</p> })}
        {move || is_older().then_some(view! { <p class="quiet">"Odvtedy pribudla nová verzia videa."</p> })}
    }
}

/// How it stands with the notes of a clip, for the list.
pub fn label(notes: &[Note]) -> impl IntoView + use<> {
    NoteState::of_all(notes).map(|state| {
        view! {
            <span class="service">
                <span>"Pripomienky"</span>
                <span class=format!("label {}", state.key())>{words::note(state)}</span>
            </span>
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(text: &str, seconds: Option<u32>) -> Draft {
        let place = seconds.map(|seconds| (seconds, Some("old".into())));
        Draft { text: text.into(), place, tried: None }
    }

    #[test]
    fn the_same_words_go_out_with_the_same_key() {
        let mut one = draft("a", None);
        let first = one.to_send(Some("v1".into()), || "one".into());
        one.tried = Some(first.clone());
        assert_eq!(one.to_send(Some("v2".into()), || panic!("it was sent already")), first);
        one.text = "ab".into();
        assert_eq!(one.to_send(Some("v2".into()), || "two".into()).key, "two");
        // Written back as it was.
        one.text = "a".into();
        assert_eq!(one.to_send(None, || panic!("it was sent already")), first);
        one.place = Some((3, None));
        assert_eq!(one.to_send(None, || "three".into()).seconds, Some(3));
    }

    #[test]
    fn a_time_belongs_to_the_video_from_which_it_was_taken() {
        let sent = draft("a", Some(23)).to_send(Some("new".into()), || "one".into());
        assert_eq!((sent.seconds, sent.fingerprint.as_deref()), (Some(23), Some("old")));
        let sent = draft("a", None).to_send(Some("new".into()), || "one".into());
        assert_eq!((sent.seconds, sent.fingerprint.as_deref()), (None, Some("new")));
    }

    #[test]
    fn a_note_has_arrived_when_its_key_is_there() {
        let mut one = draft("a", None);
        let sent = one.to_send(None, || "one".into());
        let note = Note {
            id: 1,
            clip: "klip".into(),
            state: NoteState::Sent,
            seconds: None,
            text: "a".into(),
            who: "b".into(),
            when: String::new(),
            fingerprint: None,
            answer: None,
            key: "one".into(),
            plan: None,
        };
        assert!(!one.has_arrived(std::slice::from_ref(&note)));
        one.tried = Some(sent);
        assert!(one.has_arrived(std::slice::from_ref(&note)));
        assert!(!one.has_arrived(&[]));
        // What is in the box now is not what was sent.
        one.text = "ab".into();
        assert!(!one.has_arrived(&[note]));
    }
}
