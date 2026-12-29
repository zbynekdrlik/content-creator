//! The comments on YouTube, and the field where a person answers one. What strangers have written is
//! only ever shown as text.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use cc_core::api::Purpose;
use cc_core::stats::{Login, Reader};
use cc_core::talk::{
    Comment, Comments, Given, Replied, SendReply, Talk, Thread, UNKNOWN, reply_problem,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::connect::ConnectKey;
use crate::notes::new_key;
use crate::{server, words};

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
    /// Our own server has not answered.
    Silent,
}

impl Draft {
    /// What goes out with a press. Nothing when one is on its way or its end is not known: then a
    /// person has to look first.
    fn press(&mut self, comment: &str, new_key: impl FnOnce() -> String) -> Option<SendReply> {
        let is_stopped = self.is_busy || self.came == Some(Came::Unknown);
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
            Ok(Replied::Unknown) => self.came = Some(Came::Unknown),
            Err(why) if why == server::SILENT => self.came = Some(Came::Silent),
            // The server has said that it did not even begin.
            Err(why) => (self.key, self.came) = (None, Some(Came::Refused(why))),
        }
    }

    /// The person has looked, and it is not there.
    fn again(&mut self) {
        (self.key, self.came) = (None, None);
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
    let unclear = Memo::new(move |_| thread.with(|thread| thread.unclear.clone()));
    let can_reply = Memo::new(move |_| thread.with(|thread| thread.can_reply));
    let id = StoredValue::new(first.with_untracked(|first| first.id.clone()));
    let draft = RwSignal::from(expect_context::<Drafts>().of(&id.get_value()));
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
        {move || {
            // While the person has the field with the same words before them, once is enough.
            let is_told = draft.with(|draft| draft.came == Some(Came::Unknown));
            unclear.get().filter(|_| !is_told).map(|when| {
                view! { <p class="problem">{words::unclear_reply(&words::when_of(&when))}</p> }
            })
        }}
        <Show
            when=move || can_reply.get()
            fallback=|| view! { <p class="quiet">"Na tento komentár YouTube odpovedať nedovolí."</p> }
        >
            <Answer id draft channel load />
        </Show>
    }
}

#[component]
fn Answer(
    id: StoredValue<String>,
    draft: RwSignal<Draft>,
    channel: Memo<Option<String>>,
    load: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let field = format!("reply-{}", id.get_value());
    let is = move |what: fn(&Draft) -> bool| Memo::new(move |_| draft.with(what));
    let is_open = is(|draft| draft.is_open);
    let is_busy = is(|draft| draft.is_busy);
    let is_unknown = is(|draft| draft.came == Some(Came::Unknown));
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
        draft.with(|draft| draft.came.clone()).map(|came| {
            let (class, words) = match came {
                Came::Sent => {
                    ("good", "Odpoveď je na YouTube. Tu sa môže objaviť o chvíľu.".into())
                }
                Came::Refused(why) => ("problem", why),
                Came::Unknown => ("problem", UNKNOWN.into()),
                Came::Silent => ("problem", words::REPLY_SILENT.into()),
            };
            view! { <p class=class role="alert">{words}</p> }
        })
    };
    let name = move || {
        let channel = channel.get().unwrap_or_else(|| "nášho kanála".into());
        format!("Odpoveď uvidia všetci na YouTube pod menom {channel}.")
    };
    view! {
        <Show when=move || !is_open.get()>
            {came}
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
        <Show when=move || is_open.get()>
            <label for=field.clone()>"Vaša odpoveď"</label>
            <textarea
                id=field.clone()
                rows="3"
                prop:value=move || draft.with(|draft| draft.text.clone())
                on:input:target=move |event| draft.update(|draft| draft.text = event.target().value())
                readonly=move || is_fixed.get()
            ></textarea>
            {move || {
                let is_empty = draft.with(|draft| draft.text.trim().is_empty());
                let words = problem.get().filter(|_| !is_empty);
                words.map(|words| view! { <p class="problem">{words}</p> })
            }}
            <p class="quiet">{name}</p>
            {came}
            <Show
                when=move || is_unknown.get()
                fallback=move || view! {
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
                }
            >
                <div class="keys">
                    <button
                        type="button"
                        class="ws-key"
                        on:click=move |_| {
                            draft.set(Draft::default());
                            load();
                        }
                    >
                        "Je tam"
                    </button>
                    <button
                        type="button"
                        class="ws-key"
                        on:click=move |_| draft.update(Draft::again)
                    >
                        "Nie je tam"
                    </button>
                </div>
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
        one.again();
        assert_eq!(one.press("Ug", || "two".into()).unwrap().key, "two");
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
