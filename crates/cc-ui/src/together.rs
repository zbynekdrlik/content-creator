//! One press for more services, each of which gets an attempt or a plan of its own. And the key that
//! throws away a clip that a person has brought.

use std::collections::BTreeSet;

use cc_core::api::{self, Connection};
use cc_core::plan::PlanState;
use cc_core::{Service, problems};
use jiff::civil::DateTime;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::card::Unsaved;
use crate::others::{Others, Question, Wanted, question};
use crate::plan::{Choose, Choosing};
use crate::{Told, server, words};

/// Whether this one can go out now, as its own card would let it.
fn is_free(post: &api::Post) -> bool {
    let is_waiting = post.plan.as_ref().is_some_and(|plan| plan.state == PlanState::Waiting);
    post.state.edit().is_ok()
        && !is_waiting
        && post.connection == Connection::Ready
        && problems(post.service, &post.text).is_empty()
}

#[component]
pub fn Together(
    slug: String,
    clip: Memo<Option<api::Clip>>,
    watched: RwSignal<Option<String>>,
    is_new: Memo<bool>,
    has_open_note: Memo<bool>,
    newest_note: Memo<i64>,
) -> impl IntoView {
    let told = expect_context::<Told>();
    let is_unsaved = expect_context::<Unsaved>().is_of(slug.clone());
    let slug = StoredValue::new(slug);
    let free = Memo::new(move |_| {
        let of = |clip: &api::Clip| {
            clip.posts.iter().filter(|post| is_free(post)).map(|post| post.service).collect()
        };
        clip.with(|clip| clip.as_ref().map(of).unwrap_or_else(Vec::new))
    });
    // Nothing is chosen for the person.
    let chosen = RwSignal::new(BTreeSet::<Service>::new());
    Effect::new(move |_| {
        let free = free.get();
        if chosen.with_untracked(|all| all.iter().any(|one| !free.contains(one))) {
            chosen.update(|all| all.retain(|one| free.contains(one)));
        }
    });
    let is_busy = RwSignal::new(false);
    let troubles = RwSignal::new(Vec::<String>::new());
    let is_planning = RwSignal::new(false);
    let is_asked = RwSignal::new(false);
    Effect::new(move |_| {
        // The question was about these services, and the notes that were there.
        chosen.track();
        newest_note.track();
        is_asked.set(false);
    });
    let is_right = Memo::new(move |_| {
        chosen.with(|all| !all.is_empty())
            && !is_unsaved.get()
            && !is_new.get()
            && watched.with(Option::is_some)
    });
    let can_go = Memo::new(move |_| is_right.get() && !is_busy.get());
    // Whether the clip is there already by another way.
    let asked = RwSignal::new(None::<Question>);
    Effect::new(move |_| {
        // The question was about these services and this video, and the notes that were there.
        chosen.track();
        newest_note.track();
        watched.track();
        is_right.track();
        asked.set(None);
    });
    let is_asked_there = Memo::new(move |_| asked.with(Option::is_some));
    let go = move |wanted: Wanted, is_answered: bool| {
        if !can_go.get_untracked() {
            return;
        }
        // What the person sees at this moment.
        let fingerprint = watched.get_untracked().unwrap_or_default();
        let seen_note = newest_note.get_untracked();
        let posts = clip.with_untracked(|clip| {
            clip.as_ref().map(|clip| clip.posts.clone()).unwrap_or_default()
        });
        let chosen_now = chosen.get_untracked();
        is_busy.set(true);
        troubles.set(Vec::new());
        spawn_local(async move {
            let slug = slug.get_value();
            for service in chosen_now.iter().filter(|_| !is_answered) {
                if let Some(new) = question(&slug, *service, wanted).await {
                    let _ = is_planning.try_set(false);
                    let _ = asked.try_set(Some(new));
                    let _ = is_busy.try_set(false);
                    return;
                }
            }
            let _ = asked.try_set(None);
            for post in posts.into_iter().filter(|post| chosen_now.contains(&post.service)) {
                let service = post.service;
                let (seen, fingerprint) = (post.text, fingerprint.clone());
                let answer = match wanted {
                    Wanted::At(at) => {
                        let visibility = post.visibility;
                        let plan = api::MakePlan { seen, fingerprint, at, visibility, seen_note };
                        server::plan(&slug, service, &plan).await
                    }
                    Wanted::Now => {
                        server::press(&slug, service, seen, fingerprint, seen_note).await
                    }
                };
                match answer {
                    Ok(clip) => told.put(clip),
                    // The others go on: each is for itself.
                    Err(words) => {
                        let _ = troubles.try_update(|all| {
                            all.push(format!("{}: {words}", service.name()));
                        });
                    }
                }
            }
            told.load().await;
            let _ = is_busy.try_set(false);
            let _ = is_planning.try_set(false);
        });
    };
    let press = move |_| {
        if has_open_note.get_untracked() {
            is_asked.set(true);
        } else {
            go(Wanted::Now, false);
        }
    };
    let confirm = Callback::new(move |at: DateTime| go(Wanted::At(at), false));
    let already = Callback::new(move |()| {
        let find = |clip: &api::Clip| {
            let mut posts = clip.posts.iter();
            let post = posts.find(|post| {
                post.service.is_asked_for_others()
                    && chosen.with_untracked(|c| c.contains(&post.service))
            });
            post.map(|post| (post.service, post.attempt))
        };
        let post = clip.with_untracked(|clip| clip.as_ref().and_then(find));
        let Some((service, attempt)) = post.filter(|_| !is_busy.get_untracked()) else { return };
        is_busy.set(true);
        spawn_local(async move {
            // Then it is not free any more, and so not chosen.
            match server::already(&slug.get_value(), service, attempt).await {
                Ok(clip) => told.put(clip),
                Err(words) => {
                    let _ = troubles.try_set(vec![format!("{}: {words}", service.name())]);
                    told.load().await;
                }
            }
            let _ = is_busy.try_set(false);
        });
    });
    let more = move || {
        let is_more = chosen.with(|all| all.len() > 1);
        is_more.then_some("Ak už tam je, ostatné vybrané siete potom zverejnite novým stlačením.")
    };
    let back = Callback::new(move |()| is_planning.set(false));
    let ticks = move || {
        let posts = clip.with(|clip| clip.as_ref().map(|c| c.posts.clone()).unwrap_or_default());
        let tick = |post: api::Post| {
            let service = post.service;
            let is_off = !is_free(&post);
            let (class, label) = words::label_of(&post);
            view! {
                <label class="tick" class:off=is_off>
                    <input
                        type="checkbox"
                        disabled=move || is_off || is_busy.get()
                        prop:checked=move || chosen.with(|all| all.contains(&service))
                        on:change:target=move |event| {
                            let is_on = event.target().checked();
                            chosen.update(|all| {
                                if is_on { all.insert(service) } else { all.remove(&service) };
                            });
                        }
                    />
                    <span>{service.name()}</span>
                    <span class=format!("label {class}")>{label}</span>
                </label>
            }
        };
        posts.into_iter().map(tick).collect_view()
    };
    let is_of_use = Memo::new(move |_| free.with(|free| free.len() > 1) || is_busy.get());
    let has_troubles = move || troubles.with(|all| !all.is_empty());

    view! {
        <Show when=move || is_of_use.get() || has_troubles()>
            <section class="card" aria-label="Zverejniť naraz">
                <header><h2>"Zverejniť naraz"</h2></header>
                <p class="quiet">"Vyberte, kam má video ísť. Texty sú na kartách nižšie."</p>
                <div>{ticks}</div>
                <Show when=move || is_unsaved.get()>
                    <p class="problem">"Najprv uložte zmenené texty."</p>
                </Show>
                {move || {
                    let line = |words| view! { <p class="problem" role="alert">{words}</p> };
                    troubles.get().into_iter().map(line).collect_view()
                }}
                <Show
                    when=move || is_planning.get()
                    fallback=move || view! {
                        <div class="keys">
                            <button
                                type="button"
                                class="ws-key main"
                                disabled=move || !can_go.get() || is_asked.get() || is_asked_there.get()
                                on:click=press
                            >
                                "Zverejniť vybrané"
                            </button>
                            <button
                                type="button"
                                class="ws-key"
                                disabled=move || !can_go.get() || is_asked.get() || is_asked_there.get()
                                on:click=move |_| is_planning.set(true)
                            >
                                "Naplánovať vybrané"
                            </button>
                        </div>
                    }
                >
                    <Choose
                        key="together"
                        choosing=Choosing::New
                        from=None
                        has_open_note
                        newest_note
                        is_off=Signal::derive(move || !can_go.get())
                        confirm
                        back
                    />
                </Show>
                // Below the key, so that the second click of a nervous finger does not answer it.
                {move || asked.get().map(|question| view! {
                    <Others
                        question
                        is_off=is_busy
                        yes=already
                        no=Callback::new(move |wanted| go(wanted, true))
                        back=Callback::new(move |()| asked.set(None))
                        more=more()
                    />
                })}
                <Show when=move || is_asked.get()>
                    <p role="alert">"K videu je otvorená pripomienka. Naozaj zverejniť túto verziu?"</p>
                    <div class="keys">
                        <button type="button" class="ws-key" on:click=move |_| is_asked.set(false)>
                            "Nie, počkať"
                        </button>
                        <button
                            type="button"
                            class="ws-key main"
                            on:click=move |_| {
                                is_asked.set(false);
                                go(Wanted::Now, false);
                            }
                        >
                            "Áno, zverejniť"
                        </button>
                    </div>
                </Show>
            </section>
        </Show>
    }
}

#[component]
pub fn Discard(slug: String, clip: Memo<Option<api::Clip>>) -> impl IntoView {
    let told = expect_context::<Told>();
    let slug = StoredValue::new(slug);
    let can = Memo::new(move |_| clip.with(|clip| clip.as_ref().is_some_and(|c| c.can_discard)));
    let (is_asked, is_busy) = (RwSignal::new(false), RwSignal::new(false));
    let trouble = RwSignal::new(None::<String>);
    let discard = move |_| {
        if is_busy.get_untracked() {
            return;
        }
        is_busy.set(true);
        spawn_local(async move {
            match server::discard(&slug.get_value()).await {
                Ok(()) => {
                    let _ = window().location().set_hash("/");
                    told.load().await;
                }
                Err(words) => {
                    let _ = trouble.try_set(Some(words));
                    let _ = is_asked.try_set(false);
                    told.load().await;
                }
            }
            let _ = is_busy.try_set(false);
        });
    };
    view! {
        <Show when=move || can.get()>
            <section class="card" aria-label="Zahodiť video">
                <p class="quiet">"Toto video ste pridali cez stránku a ešte nikde nevyšlo."</p>
                <Show
                    when=move || is_asked.get()
                    fallback=move || view! {
                        <div class="keys">
                            <button type="button" class="ws-key" on:click=move |_| is_asked.set(true)>
                                "Zahodiť video"
                            </button>
                        </div>
                    }
                >
                    <p role="alert">"Video sa zo servera natrvalo zmaže."</p>
                    <div class="keys">
                        <button type="button" class="ws-key" on:click=move |_| is_asked.set(false)>
                            "Nechať"
                        </button>
                        <button type="button" class="ws-key" disabled=is_busy on:click=discard>
                            "Áno, zmazať"
                        </button>
                    </div>
                </Show>
                {move || trouble.get().map(|words| view! { <p class="problem" role="alert">{words}</p> })}
            </section>
        </Show>
    }
}
