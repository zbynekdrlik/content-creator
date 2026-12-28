use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use cc_core::{Service, State, Text, account_name, api, counts, problems};
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen_futures::JsFuture;

use crate::{Told, server, words};

/// A text in the hands of a person: what it began from, and what is written now.
#[derive(Clone, Default, PartialEq)]
struct Draft {
    seen: Text,
    now: Text,
}

type Drafts = HashMap<(String, Service), Draft>;

/// What was written and not saved when somebody went to another clip. It is there when they return.
#[derive(Clone, Default)]
pub struct Unsaved(Arc<Mutex<Drafts>>);

impl Unsaved {
    fn with<T>(&self, use_it: impl FnOnce(&mut Drafts) -> T) -> T {
        use_it(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// One service: its text, how far it is, and the press.
#[component]
pub fn Card(slug: String, service: Service, post: Memo<Option<api::Post>>) -> impl IntoView {
    let told = expect_context::<Told>();
    let unsaved = expect_context::<Unsaved>();
    let key = (slug.clone(), service);
    let slug = StoredValue::new(slug);

    let draft = RwSignal::new(unsaved.with(|all| all.remove(&key)).unwrap_or_default());
    let is_changed = Memo::new(move |_| draft.with(|draft| draft.seen != draft.now));
    // A new text of the server is shown, unless the person is writing.
    Effect::new(move |_| {
        let Some(text) = post.with(|post| post.as_ref().map(|post| post.text.clone())) else {
            return;
        };
        if draft.with_untracked(|draft| draft.seen == draft.now && draft.seen != text) {
            draft.set(Draft { seen: text.clone(), now: text });
        }
    });
    on_cleanup(move || {
        if let Some(draft) = draft.try_get_untracked().filter(|draft| draft.seen != draft.now) {
            unsaved.with(|all| all.insert(key, draft));
        }
    });

    let state = Memo::new(move |_| post.with(|p| p.as_ref().map(|p| p.state).unwrap_or_default()));
    let is_connected =
        Memo::new(move |_| post.with(|p| p.as_ref().is_some_and(|p| p.is_connected)));
    let is_open = Memo::new(move |_| state.get().edit().is_ok());
    let is_right = Memo::new(move |_| draft.with(|draft| problems(service, &draft.now).is_empty()));

    // From the press of any button until the server has answered.
    let is_busy = RwSignal::new(false);
    let trouble = RwSignal::new(None::<String>);
    let answered = move |answer: Result<api::Clip, String>| {
        match answer {
            Ok(clip) => told.put(clip),
            Err(words) => trouble.set(Some(words)),
        }
        is_busy.set(false);
    };
    let begin = move || {
        trouble.set(None);
        !is_busy.try_update(|busy| std::mem::replace(busy, true)).unwrap_or(true)
    };

    let save = move |_| {
        if !begin() {
            return;
        }
        spawn_local(async move {
            let Draft { seen, now } = draft.get_untracked();
            let answer = server::save(&slug.get_value(), service, seen, now.clone()).await;
            if answer.is_ok() {
                // Something may have been written meanwhile, and stays.
                draft.update(|draft| draft.seen = now);
            }
            answered(answer);
        });
    };
    let press = move |_| {
        if !begin() {
            return;
        }
        spawn_local(async move {
            let seen = draft.with_untracked(|draft| draft.now.clone());
            answered(server::press(&slug.get_value(), service, seen).await);
        });
    };
    let looked = move |is_there: bool| {
        if !begin() {
            return;
        }
        spawn_local(async move {
            answered(server::looked(&slug.get_value(), service, is_there).await);
        });
    };

    let account = move || {
        let address = post.with(|post| post.as_ref()?.account.clone())?;
        let name = account_name(&address).to_owned();
        Some(view! {
            <p class="quiet">
                "Účet: "
                <a href=address target="_blank" rel="noopener noreferrer">{name}</a>
            </p>
        })
    };

    let id = format!("text-{}", service.key());
    let title_id = format!("title-{}", service.key());
    let title = service.has_title().then(|| {
        view! {
            <label for=title_id.clone()>"Názov"</label>
            <input
                id=title_id.clone()
                type="text"
                prop:value=move || draft.with(|draft| draft.now.title.clone())
                on:input:target=move |event| draft.update(|draft| draft.now.title = event.target().value())
                readonly=move || !is_open.get()
            />
        }
    });
    let limits = move || {
        draft
            .with(|draft| counts(service, &draft.now))
            .into_iter()
            .map(|count| {
                let words = format!(
                    "{}: {} / {}",
                    count.what,
                    words::number(count.is),
                    words::number(count.most)
                );
                view! { <span class:problem=count.is_over()>{words}</span> }
            })
            .collect_view()
    };
    let faults = move || {
        let all = draft.with(|draft| problems(service, &draft.now));
        let shown = all.into_iter().map(|p| view! { <p class="problem">{p.words()}</p> });
        is_open.get().then(|| shown.collect_view())
    };

    view! {
        <section class="card" aria-label=service.name()>
            <header>
                <h2>{service.name()}</h2>
                <span class=move || format!("label {}", state.get().key())>
                    {move || words::label(service, state.get())}
                </span>
            </header>
            {account}
            <Outcome service post state />
            <Show when=move || state.get() == State::Unknown>
                <div class="keys">
                    <button type="button" class="ws-key" disabled=is_busy on:click=move |_| looked(true)>
                        "Video tam je"
                    </button>
                    <button type="button" class="ws-key" disabled=is_busy on:click=move |_| looked(false)>
                        "Video tam nie je"
                    </button>
                </div>
            </Show>
            {title}
            <label for=id.clone()>"Popis"</label>
            <textarea
                id=id
                rows="5"
                prop:value=move || draft.with(|draft| draft.now.text.clone())
                on:input:target=move |event| draft.update(|draft| draft.now.text = event.target().value())
                readonly=move || !is_open.get()
            ></textarea>
            <p class="limits">{limits}</p>
            {faults}
            {(service == Service::Tiktok).then(|| view! { <Tiktok draft trouble /> })}
            <Show when=move || is_open.get()>
                <Show when=move || !is_connected.get()>
                    <p class="quiet">"Účet nie je pripojený."</p>
                </Show>
                <Show when=move || is_changed.get()>
                    <p class="quiet">"Zmeny nie sú uložené. Zverejniť sa dá až po uložení."</p>
                </Show>
                <div class="keys">
                    <button
                        type="button"
                        class="ws-key"
                        disabled=move || is_busy.get() || !is_changed.get()
                        on:click=save
                    >
                        "Uložiť"
                    </button>
                    <button
                        type="button"
                        class="ws-key main"
                        disabled=move || {
                            is_busy.get() || is_changed.get() || !is_connected.get() || !is_right.get()
                        }
                        on:click=press
                    >
                        "Zverejniť"
                    </button>
                </div>
            </Show>
            {move || trouble.get().map(|words| view! { <p class="problem" role="alert">{words}</p> })}
        </section>
    }
}

/// What came of the last press.
#[component]
fn Outcome(service: Service, post: Memo<Option<api::Post>>, state: Memo<State>) -> impl IntoView {
    let meaning =
        move || words::meaning(service, state.get()).map(|words| view! { <p>{words}</p> });
    let about = move || {
        let post = post.get()?;
        let link = post.link.map(|link| {
            view! { <a href=link target="_blank" rel="noopener noreferrer">{words::open(service)}</a> }
        });
        let answer =
            matches!(post.state, State::Failed | State::Unknown).then_some(post.answer).flatten();
        let answer = answer.map(|answer| {
            view! { <details><summary>"Podrobnosti pre technika"</summary><code>{answer}</code></details> }
        });
        Some(view! { {post.note.map(|note| view! { <p>{note}</p> })} {link} {answer} })
    };
    view! { <div class="result" role="status">{meaning}{about}</div> }
}

/// TikTok takes no text from us, so the person carries it over.
#[component]
fn Tiktok(draft: RwSignal<Draft>, trouble: RwSignal<Option<String>>) -> impl IntoView {
    let is_copied = RwSignal::new(false);
    let copy = move |_| {
        spawn_local(async move {
            let text = draft.with_untracked(|draft| draft.now.text.clone());
            let copied = JsFuture::from(window().navigator().clipboard().write_text(&text)).await;
            is_copied.set(copied.is_ok());
            if copied.is_err() {
                trouble.set(Some(
                    "Popis sa nepodarilo skopírovať. Označte ho a skopírujte ručne.".into(),
                ));
            }
        });
    };
    // The text on the page is another one again.
    Effect::new(move |_| {
        draft.track();
        is_copied.set(false);
    });
    view! {
        <p class="quiet">
            "Na TikToku sa video nezverejní hneď: príde ako správa do aplikácie TikTok. Tam ho otvoríte, vložíte skopírovaný popis a zverejníte."
        </p>
        <button type="button" class="ws-key" on:click=copy>
            {move || if is_copied.get() { "Skopírované" } else { "Kopírovať popis" }}
        </button>
    }
}
