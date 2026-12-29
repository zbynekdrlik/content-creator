//! The comments on YouTube, and the field where a person answers one. What strangers have written is
//! only ever shown as text.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use cc_core::api::Purpose;
use cc_core::stats::{Login, Reader};
use cc_core::talk::{
    Comment, Comments, Given, LookedReply, Open, Replied, SENDING, SendReply, Talk, Thread,
    UNKNOWN, reply_problem,
};
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::connect::ConnectKey;
use crate::early::until;
use crate::notes::new_key;
use crate::{server, words};

/// So long before it is asked again what came of an answer that is on its way.
const AGAIN: u32 = 2_000;

/// So many seconds after a press the server lets somebody say that the answer is not there.
const WAIT: u32 = 10 * 60;

/// An answer in the hands of a person.
#[derive(Clone, Debug, Default, PartialEq)]
struct Draft {
    is_open: bool,
    text: String,
    /// Of the press of which nobody knows yet what came of it. As long as it is here the text stays
    /// as it is, and another press goes with the same key: the server sends it once.
    key: Option<String>,
    is_busy: bool,
    came: Option<Came>,
}

#[derive(Clone, Debug, PartialEq)]
enum Came {
    Sent,
    Refused(String),
    /// YouTube was asked and has not said.
    Unknown,
    /// It is still on its way.
    Sending,
    /// Our own server has not answered.
    Silent,
}

impl Draft {
    /// The press whose end is not known here.
    fn open(&self) -> Option<Open> {
        let is_sending = match self.came {
            Some(Came::Unknown) => false,
            Some(Came::Sending) => true,
            _ => return None,
        };
        // Until the server has said how long it is.
        Some(Open { key: self.key.clone()?, when: String::new(), is_sending, wait: WAIT })
    }

    /// What goes out with a press. Nothing when one is on its way or its end is not known: then a
    /// person has to look first.
    fn press(&mut self, comment: &str, new_key: impl FnOnce() -> String) -> Option<SendReply> {
        let is_stopped = self.is_busy || self.open().is_some();
        if is_stopped || reply_problem(&self.text).is_some() {
            return None;
        }
        self.is_busy = true;
        self.came = None;
        let key = self.key.get_or_insert_with(new_key).clone();
        Some(SendReply { key, comment: comment.into(), text: self.text.clone() })
    }

    fn end(&mut self, answer: Result<Replied, String>) {
        self.is_busy = false;
        match answer {
            Ok(Replied::Sent) => *self = Self { came: Some(Came::Sent), ..Self::default() },
            Ok(Replied::Refused(why)) => (self.key, self.came) = (None, Some(Came::Refused(why))),
            Ok(Replied::Sending) => self.came = Some(Came::Sending),
            Ok(Replied::Unknown) => self.came = Some(Came::Unknown),
            Err(why) if why == server::SILENT => self.came = Some(Came::Silent),
            // The server has said that it did not even begin.
            Err(why) => (self.key, self.came) = (None, Some(Came::Refused(why))),
        }
    }

    /// The person has looked for the answer of the press `key`. The text of one that is not there may
    /// go once more, and what is written here as another answer stays in any case.
    fn decided(&mut self, key: &str, is_there: bool) {
        if self.key.as_deref() != Some(key) {
            self.came = None;
        } else if is_there {
            *self = Self::default();
        } else {
            (self.key, self.came) = (None, None);
        }
    }
}

/// By the comment. They stay when somebody goes to another clip and back, also in the middle of a
/// press.
#[derive(Clone, Default)]
pub struct Drafts(Arc<Mutex<HashMap<String, ArcRwSignal<Draft>>>>);

impl Drafts {
    fn of(&self, comment: &str) -> ArcRwSignal<Draft> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.entry(comment.into()).or_default().clone()
    }
}

#[component]
pub fn Comments(slug: String) -> impl IntoView {
    let slug = StoredValue::new(slug);
    let told = RwSignal::new(None::<Result<Talk, String>>);
    let load = move || {
        spawn_local(async move {
            let Some(slug) = slug.try_get_value() else { return };
            let answer = server::comments(&slug).await;
            told.try_set(Some(answer));
        });
    };
    load();
    // Alone these decide what is drawn anew: a field in which somebody writes stays.
    let threads = Memo::new(move |_| {
        told.with(|told| match told {
            Some(Ok(Talk { comments: Comments::Given(given), .. })) => given.list.clone(),
            _ => Vec::new(),
        })
    });
    let channel =
        Memo::new(move |_| told.with(|told| told.as_ref()?.as_ref().ok()?.reader.channel.clone()));
    let body = move || {
        told.with(|told| match told {
            None => view! { <p class="quiet">"Načítava sa…"</p> }.into_any(),
            Some(Err(words)) => view! { <p class="problem">{words.clone()}</p> }.into_any(),
            Some(Ok(Talk { reader, comments })) => {
                let (reader, slug) = (reader.clone(), slug.get_value());
                // Beside the reason why the login is not used these words say nothing.
                let is_refused = matches!(reader.login, Login::Refused(_));
                let words = comments.words().filter(|_| !is_refused);
                let is_other = *comments == Comments::OtherChannel;
                let is_more = matches!(comments, Comments::Given(Given { is_more: true, .. }));
                view! {
                    {words.map(|words| view! { <p>{words}</p> })}
                    <Who reader is_other slug />
                    {is_more.then_some(view! { <p class="quiet">"Tu je najnovších 100 komentárov, staršie sú na YouTube."</p> })}
                }
                .into_any()
            }
        })
    };
    view! {
        <section class="card talk" aria-label="Komentáre">
            <header>
                <h2>"Komentáre"</h2>
                <span class="quiet">"YouTube"</span>
            </header>
            {body}
            <Show when=move || !threads.with(Vec::is_empty)>
                <ul>
                    <For each=move || threads.get() key=|thread| thread.first.id.clone() let:thread>
                        {
                            let id = thread.first.id.clone();
                            let newest = Memo::new(move |old: Option<&Thread>| {
                                let new = threads.with(|all| {
                                    all.iter().find(|one| one.first.id == id).cloned()
                                });
                                new.or_else(|| old.cloned()).unwrap_or_else(|| thread.clone())
                            });
                            view! { <li><One thread=newest channel load /></li> }
                        }
                    </For>
                </ul>
            </Show>
        </section>
    }
}

/// Whose login it is, and before it is connected what it could do.
#[component]
fn Who(reader: Reader, is_other: bool, slug: String) -> impl IntoView {
    let label = match reader.login {
        Login::Ready if is_other => "Pripojiť iný kanál",
        Login::Ready => {
            let name = reader.channel;
            return name
                .map(|name| view! { <p class="quiet">{format!("Kanál na YouTube: {name}")}</p> })
                .into_any();
        }
        _ => "Pripojiť komentáre",
    };
    let why = match reader.login {
        Login::Refused(why) => Some(view! { <p class="problem">{why}</p> }),
        _ => None,
    };
    let key = reader.can_connect.then(|| {
        view! {
            <p>{words::CONNECT_COMMENTS}</p>
            <p>
                {words::COMMENTS_COULD}
                <a href="https://myaccount.google.com/connections" target="_blank" rel="noopener noreferrer">
                    "myaccount.google.com/connections"
                </a>
                "."
            </p>
            <ConnectKey clip=slug purpose=Purpose::Comment label />
        }
    });
    view! { {why} {key} }.into_any()
}

#[component]
fn Said(comment: Comment) -> impl IntoView {
    let likes = comment.likes.filter(|likes| *likes > 0);
    let likes = likes.map(|likes| format!(" · páči sa: {}", words::whole(likes)));
    let when = words::when_of(&comment.when);
    view! {
        <p class="state">
            <strong>{comment.who}</strong>
            {comment.is_ours.then_some(view! { <span class="label done">"My"</span> })}
        </p>
        <p class="said">{comment.text}</p>
        <p class="quiet">
            {when}
            {likes}
            " · "
            <a href=comment.link target="_blank" rel="noopener noreferrer">"Otvoriť na YouTube"</a>
        </p>
    }
}

/// A comment, the answers to it, and the field for ours.
#[component]
fn One(
    thread: Memo<Thread>,
    channel: Memo<Option<String>>,
    load: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let first = Memo::new(move |_| thread.with(|thread| thread.first.clone()));
    let replies = Memo::new(move |_| thread.with(|thread| thread.replies.clone()));
    let is_more = move || thread.with(|thread| thread.is_more);
    let can_reply = Memo::new(move |_| thread.with(|thread| thread.can_reply));
    let id = StoredValue::new(first.with_untracked(|first| first.id.clone()));
    let draft = RwSignal::from(expect_context::<Drafts>().of(&id.get_value()));
    // During a press only its key says how it stands. What was heard here last is the newest, but the
    // server knows more about the same.
    let open = Memo::new(move |_| {
        let (here, is_busy) = draft.with(|draft| (draft.open(), draft.is_busy));
        let there = thread.with(|thread| thread.open.clone());
        let is_same = |here: &Open, there: &Open| {
            here.key == there.key && here.is_sending == there.is_sending
        };
        let open = match (here, there) {
            (Some(here), Some(there)) if is_same(&here, &there) => Some(there),
            (here, there) => here.or(there),
        };
        open.filter(|_| !is_busy)
    });
    let sending = Memo::new(move |_| open.get().filter(|open| open.is_sending).map(|o| o.key));
    Effect::new(move |_| {
        let Some(key) = sending.get() else { return };
        let slug = crate::slug_in_address().unwrap_or_default();
        spawn_local(async move {
            loop {
                TimeoutFuture::new(AGAIN).await;
                if sending.try_get_untracked().flatten().as_ref() != Some(&key) {
                    return;
                }
                let came = server::reply_came(&slug, &key).await;
                if came.is_err() || came == Ok(Replied::Sending) {
                    continue;
                }
                draft.try_update(|draft| {
                    if draft.key.as_ref() == Some(&key) {
                        draft.end(came);
                    }
                });
                load();
            }
        });
    });
    view! {
        {move || view! { <Said comment=first.get() /> }}
        <Show when=move || !replies.with(Vec::is_empty)>
            <ul>
                {move || {
                    let one = |comment| view! { <li><Said comment /></li> };
                    replies.get().into_iter().map(one).collect_view()
                }}
            </ul>
        </Show>
        <Show when=is_more>
            <p class="quiet">"Ďalšie odpovede sú na YouTube."</p>
        </Show>
        <Show
            when=move || can_reply.get() || open.with(Option::is_some)
            fallback=|| view! { <p class="quiet">"Na tento komentár YouTube odpovedať nedovolí."</p> }
        >
            <Answer id draft open channel load />
        </Show>
    }
}

#[component]
fn Answer(
    id: StoredValue<String>,
    draft: RwSignal<Draft>,
    /// An answer to this comment whose end is not known. As long as it is here no other one goes.
    open: Memo<Option<Open>>,
    channel: Memo<Option<String>>,
    load: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let field = format!("reply-{}", id.get_value());
    let is = move |what: fn(&Draft) -> bool| Memo::new(move |_| draft.with(what));
    let is_open = is(|draft| draft.is_open);
    let is_busy = is(|draft| draft.is_busy);
    let is_free = Memo::new(move |_| open.with(Option::is_none));
    // Its end is not known, so the words that went out stay before the person.
    let is_fixed = is(|draft| draft.key.is_some());
    let problem = Memo::new(move |_| draft.with(|draft| reply_problem(&draft.text)));
    // For the program that goes on when the person has left for another clip.
    let kept = expect_context::<Drafts>().of(&id.get_value());
    let send = StoredValue::new(move || {
        let kept = kept.clone();
        let Some(reply) = kept.try_update(|draft| draft.press(&id.get_value(), new_key)).flatten()
        else {
            return;
        };
        let slug = crate::slug_in_address().unwrap_or_default();
        spawn_local(async move {
            let answer = server::reply(&slug, &reply).await;
            kept.update(|draft| draft.end(answer));
            load();
        });
    });
    let came = move || {
        draft.with(|draft| draft.came.clone()).and_then(|came| {
            let (class, words) = match came {
                // Said with the answer that is open.
                Came::Unknown | Came::Sending => return None,
                Came::Sent => {
                    ("good", "Odpoveď je na YouTube. Tu sa môže objaviť o chvíľu.".into())
                }
                Came::Refused(why) => ("problem", why),
                Came::Silent => ("problem", words::REPLY_SILENT.into()),
            };
            Some(view! { <p class=class role="alert">{words}</p> })
        })
    };
    let name = move || {
        let channel = channel.get().unwrap_or_else(|| "nášho kanála".into());
        format!("Odpoveď uvidia všetci na YouTube pod menom {channel}.")
    };
    view! {
        <Show when=move || !is_open.get()>
            {came}
            <Show when=move || is_free.get()>
                <button
                    type="button"
                    class="ws-key"
                    on:click=move |_| {
                        draft.update(|draft| (draft.is_open, draft.came) = (true, None));
                    }
                >
                    "Napísať odpoveď"
                </button>
            </Show>
        </Show>
        <Show when=move || is_open.get()>
            <label for=field.clone()>"Vaša odpoveď"</label>
            <textarea
                id=field.clone()
                rows="3"
                prop:value=move || draft.with(|draft| draft.text.clone())
                on:input:target=move |event| draft.update(|draft| draft.text = event.target().value())
                readonly=move || is_fixed.get() || !is_free.get()
            ></textarea>
            {move || {
                let is_empty = draft.with(|draft| draft.text.trim().is_empty());
                let words = problem.get().filter(|_| !is_empty);
                words.map(|words| view! { <p class="problem">{words}</p> })
            }}
            <p class="quiet">{name}</p>
            {came}
            <Show when=move || is_free.get()>
                    <div class="keys">
                        <button
                            type="button"
                            class="ws-key"
                            disabled=move || is_fixed.get()
                            on:click=move |_| draft.set(Draft::default())
                        >
                            "Zrušiť"
                        </button>
                        <button
                            type="button"
                            class="ws-key main"
                            disabled=move || is_busy.get() || problem.with(Option::is_some)
                            on:click=move |_| send.with_value(|send| send())
                        >
                            {move || if is_busy.get() { "Odosiela sa…" } else { "Odpovedať" }}
                        </button>
                    </div>
            </Show>
        </Show>
        <OpenAnswer draft open load />
    }
}

/// An answer that may be out: on its way, or a person has to look and to decide.
#[component]
fn OpenAnswer(
    draft: RwSignal<Draft>,
    open: Memo<Option<Open>>,
    load: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let is_busy = RwSignal::new(false);
    let trouble = RwSignal::new(None::<String>);
    let decide = move |is_there: bool| {
        let Some(Open { key, .. }) = open.get_untracked() else { return };
        if is_busy.try_update(|busy| std::mem::replace(busy, true)).unwrap_or(true) {
            return;
        }
        trouble.set(None);
        let slug = crate::slug_in_address().unwrap_or_default();
        spawn_local(async move {
            let looked = LookedReply { key, is_there };
            match server::looked_reply(&slug, &looked).await {
                Ok(()) => {
                    draft.try_update(|draft| draft.decided(&looked.key, is_there));
                }
                Err(why) => {
                    trouble.try_set(Some(why));
                }
            }
            is_busy.try_set(false);
            load();
        });
    };
    let when = move || {
        let when = open.get()?.when;
        let when = (!when.is_empty()).then(|| words::when_of(&when))?;
        Some(view! { <p class="quiet">{format!("Odoslané {when}.")}</p> })
    };
    let early = until(Memo::new(move |_| open.with(|open| open.as_ref().map_or(0, |o| o.wait))));
    let is_sending = move || open.with(|open| open.as_ref().is_some_and(|open| open.is_sending));
    view! {
        <Show when=move || open.with(Option::is_some)>
            <Show
                when=is_sending
                fallback=move || view! {
                    <p class="problem" role="alert">{UNKNOWN}</p>
                    {when}
                    {move || early.get().map(|when| view! { <p>{words::too_early_reply(&when)}</p> })}
                    <div class="keys">
                        <button type="button" class="ws-key" disabled=is_busy on:click=move |_| decide(true)>
                            "Je tam"
                        </button>
                        <Show when=move || early.with(Option::is_none)>
                            <button type="button" class="ws-key" disabled=is_busy on:click=move |_| decide(false)>
                                "Nie je tam"
                            </button>
                        </Show>
                    </div>
                    {move || trouble.get().map(|words| view! { <p class="problem">{words}</p> })}
                }
            >
                <p role="status">{SENDING}</p>
            </Show>
        </Show>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> Draft {
        Draft { is_open: true, text: "a".into(), ..Draft::default() }
    }

    #[test]
    fn one_press_sends_one_answer() {
        let mut one = draft();
        assert_eq!(one.press("Ug", || "one".into()).unwrap().key, "one");
        assert_eq!(one.press("Ug", || "two".into()), None, "it is on its way");
        one.end(Ok(Replied::Sent));
        assert_eq!((&*one.text, one.is_open, &one.key), ("", false, &None));
    }

    #[test]
    fn an_unknown_end_stops_every_press_until_a_person_has_looked() {
        let mut one = draft();
        one.press("Ug", || "one".into());
        one.end(Ok(Replied::Unknown));
        assert_eq!(one.press("Ug", || "two".into()), None);
        one.decided("one", false);
        assert_eq!(one.press("Ug", || "two".into()).unwrap().key, "two");
        one.end(Ok(Replied::Sending));
        assert_eq!(one.press("Ug", || "three".into()), None);
        assert!(one.open().unwrap().is_sending);
        // About the answer of somebody else.
        let mut other = Draft { key: None, ..one.clone() };
        other.decided("two", true);
        assert_eq!(&*other.text, "a");
        one.decided("two", true);
        assert_eq!(one, Draft::default());
    }

    #[test]
    fn when_our_server_is_silent_the_next_press_is_the_same_one() {
        let mut one = draft();
        one.press("Ug", || "one".into());
        one.end(Err(server::SILENT.into()));
        assert_eq!(one.press("Ug", || panic!("the old key")).unwrap().key, "one");
        // A refusal is the end of that press.
        one.end(Ok(Replied::Refused("nie".into())));
        assert_eq!(one.press("Ug", || "two".into()).unwrap().key, "two");
    }

    #[test]
    fn nothing_empty_goes_out() {
        let mut one = Draft { text: " ".into(), ..draft() };
        assert_eq!(one.press("Ug", || "one".into()), None);
        assert!(!one.is_busy);
    }
}
