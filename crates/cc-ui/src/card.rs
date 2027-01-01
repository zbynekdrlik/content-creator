use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use cc_core::api::{self, Connection, Purpose, Visibility};
use cc_core::plan::{PlanState, Stop};
use cc_core::{Service, State, Text, account_name, counts, problems};
use jiff::civil::DateTime;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen_futures::JsFuture;

use crate::connect::ConnectKey;
use crate::early::until;
use crate::others::{Others, Question, Seen, Wanted, question};
use crate::plan::{self, Choose, Choosing};
use crate::{Told, server, words};

/// A text in the hands of a person: what it began from, and what is written now.
#[derive(Clone, Default, PartialEq)]
struct Draft {
    seen: Text,
    now: Text,
}

type Drafts = HashMap<(String, Service), Draft>;

/// What was written and not saved when somebody went to another clip. It is there when they return.
#[derive(Clone)]
pub struct Unsaved {
    drafts: Arc<Mutex<Drafts>>,
    /// All that would be lost with the page, also what is being written at this moment.
    all: RwSignal<HashSet<(String, Service)>>,
}

impl Unsaved {
    pub fn new() -> Self {
        Self { drafts: Arc::default(), all: RwSignal::new(HashSet::new()) }
    }

    pub fn is_any(&self) -> Memo<bool> {
        let all = self.all;
        Memo::new(move |_| all.with(|all| !all.is_empty()))
    }

    /// Whether something written at this clip is not saved.
    pub fn is_of(&self, slug: String) -> Memo<bool> {
        let all = self.all;
        Memo::new(move |_| all.with(|all| all.iter().any(|(of, _)| *of == slug)))
    }

    fn with<T>(&self, use_it: impl FnOnce(&mut Drafts) -> T) -> T {
        use_it(&mut self.drafts.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// One service: its text, how far it is, and the press.
#[component]
pub fn Card(
    slug: String,
    service: Service,
    post: Memo<Option<api::Post>>,
    /// The fingerprint of the video that the person watches.
    watched: RwSignal<Option<String>>,
    /// Another one lies on the server.
    is_new: Memo<bool>,
    /// Somebody wants something changed at the clip, and it is not done yet.
    has_open_note: Memo<bool>,
    /// The id of the newest note on the page, or 0.
    newest_note: Memo<i64>,
) -> impl IntoView {
    let told = expect_context::<Told>();
    let unsaved = expect_context::<Unsaved>();
    let (key, all_unsaved) = ((slug.clone(), service), unsaved.all);
    let slug = StoredValue::new(slug);

    let draft = RwSignal::new(unsaved.with(|all| all.remove(&key)).unwrap_or_default());
    let is_changed = Memo::new(move |_| draft.with(|draft| draft.seen != draft.now));
    let written = key.clone();
    Effect::new(move |_| {
        let is_changed = is_changed.get();
        if all_unsaved.with_untracked(|all| all.contains(&written)) != is_changed {
            all_unsaved.update(|all| {
                if is_changed {
                    all.insert(written.clone())
                } else {
                    all.remove(&written)
                };
            });
        }
    });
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
    let connection = Memo::new(move |_| {
        post.with(|p| p.as_ref().map_or(Connection::None, |p| p.connection.clone()))
    });
    let is_ready = Memo::new(move |_| connection.get() == Connection::Ready);
    let by_hand = Memo::new(move |_| connection.get() == Connection::ByHand);
    let can_connect = Memo::new(move |_| post.with(|p| p.as_ref().is_some_and(|p| p.can_connect)));
    let visibility =
        Memo::new(move |_| post.with(|p| p.as_ref().map(|p| p.visibility).unwrap_or_default()));
    let is_said = Memo::new(move |_| post.with(|p| p.as_ref().is_some_and(|p| p.by_hand)));
    let attempt = Memo::new(move |_| post.with(|p| p.as_ref().map_or(0, |p| p.attempt)));
    let is_silent = Memo::new(move |_| post.with(|p| p.as_ref().is_some_and(|p| p.is_silent)));
    let does_not_know =
        Memo::new(move |_| post.with(|p| p.as_ref().is_some_and(|p| p.does_not_know)));
    let is_working = Memo::new(move |_| post.with(|p| p.as_ref().is_some_and(|p| p.is_working)));
    let plan = Memo::new(move |_| post.with(|p| words::planned(p.as_ref()?).cloned()));
    let plan_is = Memo::new(move |_| plan.with(|p| p.as_ref().map(|p| (p.number, p.state))));
    let is_waiting = Memo::new(move |_| matches!(plan_is.get(), Some((_, PlanState::Waiting))));
    let is_missed = Memo::new(move |_| matches!(plan_is.get(), Some((_, PlanState::Missed))));
    let is_stopped =
        Memo::new(move |_| plan.with(|p| p.as_ref().is_some_and(|p| p.stop.is_some())));
    let is_over = Memo::new(move |_| {
        plan.with(|p| p.as_ref().is_some_and(|p| p.stop.as_ref().is_some_and(Stop::is_over)))
    });
    // Nobody tells the page when the time of a plan has passed and nothing has happened.
    let good_for = Memo::new(move |_| plan.with(|p| p.as_ref().map_or(0, |p| p.good_for)));
    let good = until(good_for);
    Effect::new(move |was_good: Option<bool>| {
        let is_good = good.with(Option::is_some);
        if was_good == Some(true) && !is_good && good_for.get_untracked() > 0 {
            spawn_local(told.load());
        }
        is_good
    });
    // The text of a plan that waits is the one that goes out.
    let is_open = Memo::new(move |_| state.get().edit().is_ok() && !is_waiting.get());
    let is_right = Memo::new(move |_| draft.with(|draft| problems(service, &draft.now).is_empty()));

    // From the press of any button until the server has answered.
    let is_busy = RwSignal::new(false);
    let trouble = RwSignal::new(None::<String>);
    // Whether the clip is there already by another way.
    let asked = RwSignal::new(None::<Question>);
    let answered = move |answer: Result<api::Clip, String>| {
        asked.set(None);
        match answer {
            Ok(clip) => told.put(clip),
            Err(words) => trouble.set(Some(words)),
        }
        // The server may know more by now: another video, or what came of the press while its answer
        // was on the way.
        spawn_local(told.load());
        is_busy.set(false);
    };
    // Whoever begins to watch the new video knows what this was about.
    Effect::new(move |_| {
        watched.track();
        trouble.set(None);
    });
    // The question has ended, so "it has not answered yet" is not true any more.
    Effect::new(move |_| {
        if does_not_know.get() {
            trouble.set(None);
        }
    });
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
    let is_pressable = Memo::new(move |_| {
        is_open.get()
            && !is_changed.get()
            && is_ready.get()
            && is_right.get()
            && !is_new.get()
            && watched.with(Option::is_some)
    });
    let can_press = Memo::new(move |_| is_pressable.get() && !is_busy.get());
    // While a time is chosen the other keys are off, so that nobody takes one for another.
    let choosing = RwSignal::new(None::<Choosing>);
    Effect::new(move |_| {
        // Another plan is there, or none any more.
        plan_is.track();
        choosing.set(None);
    });
    Effect::new(move |_| {
        let is_of_no_use = match choosing.get() {
            Some(Choosing::New) => !is_pressable.get(),
            Some(Choosing::Move(_)) => is_over.get(),
            None => false,
        };
        if is_of_no_use {
            choosing.set(None);
        }
    });
    let is_asked_there = Memo::new(move |_| asked.with(Option::is_some));
    let is_looking = RwSignal::new(false);
    // What would go out. Nothing when nothing can.
    let seen = Memo::new(move |_| {
        is_pressable.get().then(|| Seen {
            posts: vec![(service, draft.with(|draft| draft.now.clone()), visibility.get())],
            fingerprint: watched.get().unwrap_or_default(),
            note: newest_note.get(),
        })
    });
    Effect::new(move |_| {
        // The question was about what the person saw.
        let seen = seen.get();
        if is_busy.get_untracked() {
            // Our own press changes the page before its answer comes, and that ends the question.
            return;
        }
        if asked
            .with(|asked| asked.as_ref().is_some_and(|asked| Some(&asked.seen) != seen.as_ref()))
        {
            asked.set(None);
            trouble.set(Some(words::CHANGED.into()));
        }
    });
    let give = move |wanted: Wanted, sent: Seen| async move {
        let Seen { mut posts, fingerprint, note: seen_note } = sent;
        let Some((_, text, visibility)) = posts.pop() else { return is_busy.set(false) };
        let slug = slug.get_value();
        answered(match wanted {
            Wanted::Now => server::press(&slug, service, text, fingerprint, seen_note, true).await,
            Wanted::At(at) => {
                let plan = api::MakePlan {
                    seen: text,
                    fingerprint,
                    at,
                    visibility,
                    seen_note,
                    knows_others: true,
                };
                server::plan(&slug, service, &plan).await
            }
        });
    };
    // Publishes or plans, after the question about the account.
    let send = move |wanted: Wanted| {
        let Some(sent) = seen.get_untracked().filter(|_| begin()) else { return };
        spawn_local(async move {
            is_looking.set(service.is_asked_for_others());
            let new = question(&slug.get_value(), service, wanted, &sent).await;
            // The page may be at another clip by now.
            let Some(now) = seen.try_get_untracked() else { return };
            is_looking.set(false);
            let is_given_up =
                wanted != Wanted::Now && choosing.get_untracked() != Some(Choosing::New);
            if now.as_ref() != Some(&sent) {
                trouble.set(Some(words::CHANGED.into()));
                is_busy.set(false);
            } else if is_given_up {
                is_busy.set(false);
            } else if new.is_some() {
                choosing.set(None);
                asked.set(new);
                is_busy.set(false);
            } else {
                give(wanted, sent).await;
            }
        });
    };
    let sure = Callback::new(move |question: Question| {
        if begin() {
            spawn_local(give(question.wanted, question.seen));
        }
    });
    let confirm = Callback::new(move |at: DateTime| {
        let plan = match choosing.get_untracked() {
            None => return,
            Some(Choosing::New) => return send(Wanted::At(at)),
            Some(Choosing::Move(plan)) => plan,
        };
        // What the person sees at this moment.
        let shift = api::MovePlan { plan, at, seen_note: newest_note.get_untracked() };
        if !begin() {
            return;
        }
        spawn_local(async move {
            answered(server::move_plan(&slug.get_value(), service, &shift).await);
        });
    });
    let cancel_plan = move |_| {
        let Some((number, _)) = plan_is.get_untracked() else { return };
        if !begin() {
            return;
        }
        spawn_local(async move {
            answered(server::cancel_plan(&slug.get_value(), service, number).await);
        });
    };
    let choose = move || {
        choosing.get().map(|now| {
            let from = plan.with_untracked(|plan| plan.as_ref().map(|plan| plan.at));
            let from = from.filter(|_| now != Choosing::New);
            let back = Callback::new(move |()| {
                trouble.set(None);
                choosing.set(None);
            });
            view! {
                <Choose key=service.key() choosing=now from has_open_note newest_note is_off=is_busy confirm back />
            }
        })
    };
    // Whether the person is asked once more. When there is nothing to ask about any more, or nothing
    // can be published, the next press begins anew.
    let is_asked = RwSignal::new(false);
    Effect::new(move |_| {
        // The question was about the notes that were there.
        newest_note.track();
        is_asked.set(false);
    });
    Effect::new(move |_| {
        if !has_open_note.get() || !can_press.get() || !is_open.get() {
            is_asked.set(false);
        }
    });
    let publish = move || send(Wanted::Now);
    let press = move |_| {
        if has_open_note.get_untracked() {
            is_asked.set(true);
        } else {
            publish();
        }
    };
    let looked = move |is_there: bool| {
        // What the person sees at this moment, and not what comes later.
        let looked = api::Looked {
            is_there,
            attempt: attempt.get_untracked(),
            is_silent: is_silent.get_untracked(),
        };
        if !begin() {
            return;
        }
        spawn_local(async move {
            answered(server::looked(&slug.get_value(), service, looked).await);
        });
    };

    let already = move || {
        let attempt = attempt.get_untracked();
        if !begin() {
            return;
        }
        spawn_local(async move {
            answered(server::already(&slug.get_value(), service, attempt).await);
        });
    };

    let take_back = move |_| {
        let attempt = attempt.get_untracked();
        if !begin() {
            return;
        }
        spawn_local(async move {
            answered(server::take_back(&slug.get_value(), service, attempt).await);
        });
    };

    // The time of the day from which somebody can say that the video is not there.
    let wait = Memo::new(move |_| post.with(|p| p.as_ref().map_or(0, |p| p.wait)));
    let early = until(wait);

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
                {move || post.with(|post| {
                    let (class, label) = words::label_of(post.as_ref()?);
                    Some(view! { <span class=format!("label {class}")>{label}</span> })
                })}
            </header>
            {account}
            // What was said about an older try would stand against the plan.
            <Show when=move || !is_waiting.get() && !is_missed.get()>
                <Outcome service post state />
            </Show>
            <div class="result" role="status">
                <plan::Told plan can_press=is_pressable />
            </div>
            <Show when=move || is_waiting.get()>
                {move || {
                    let words = words::before(visibility.get()).filter(|_| !is_stopped.get());
                    words.map(|words| view! { <p>{words}</p> })
                }}
                <p class="quiet">{words::LOCKED}</p>
                <Show when=move || is_changed.get()>
                    <p class="problem">{words::NOT_IN_PLAN}</p>
                </Show>
                <div class="keys">
                    <Show when=move || !is_over.get()>
                    <button
                        type="button"
                        class="ws-key"
                        disabled=move || is_busy.get() || choosing.get().is_some()
                        on:click=move |_| {
                            choosing.set(plan_is.get_untracked().map(|(number, _)| Choosing::Move(number)));
                        }
                    >
                        "Zmeniť čas"
                    </button>
                    </Show>
                    <button type="button" class="ws-key" disabled=is_busy on:click=cancel_plan>
                        "Zrušiť plán"
                    </button>
                </div>
                {choose}
            </Show>
            <Show when=move || state.get() == State::Unknown>
                <Show when=move || is_working.get()>
                    <p>{words::WORKING}</p>
                </Show>
                <Show when=move || does_not_know.get()>
                    <p>{words::DOES_NOT_KNOW}</p>
                </Show>
                <Show when=move || is_silent.get() && !is_working.get()>
                    <p class="problem">{words::SILENT}</p>
                </Show>
                {move || early.get().filter(|_| !is_working.get()).map(|when| view! { <p>{words::too_early(&when)}</p> })}
                <div class="keys">
                    <button type="button" class="ws-key" disabled=is_busy on:click=move |_| looked(true)>
                        "Video tam je"
                    </button>
                    <button
                        type="button"
                        class="ws-key"
                        disabled=move || is_busy.get() || is_working.get() || early.with(Option::is_some)
                        on:click=move |_| looked(false)
                    >
                        "Video tam nie je"
                    </button>
                </div>
            </Show>
            <Show when=move || is_said.get()>
                <p class="quiet">"Že je video zverejnené, potvrdil človek, nie služba."</p>
                <Show when=move || visibility.get() != Visibility::Public>
                    <p>{words::MAYBE_NOT_PUBLIC}</p>
                </Show>
                <button type="button" class="ws-key" disabled=is_busy on:click=take_back>
                    "To bol omyl"
                </button>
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
            <ByHand slug=slug.get_value() service draft watched trouble />
            <Show when=move || is_open.get()>
                <How service connection post />
            </Show>
            <Show when=move || can_connect.get()>
                <Connect slug=slug.get_value() post is_ready />
            </Show>
            <Show when=move || is_open.get()>
                {move || {
                    let words = words::before(visibility.get()).filter(|_| is_ready.get());
                    words.map(|words| view! { <p>{words}</p> })
                }}
                <Show when=move || is_changed.get()>
                    <p class="quiet">
                        "Zmeny nie sú uložené."
                        {move || (!by_hand.get()).then_some(" Zverejniť sa dá až po uložení.")}
                    </p>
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
                </div>
                <Show when=move || !by_hand.get()>
                    <div class="keys">
                        <button
                            type="button"
                            class="ws-key main"
                            disabled=move || {
                                !can_press.get()
                                    || is_asked.get()
                                    || is_asked_there.get()
                                    || choosing.get().is_some()
                            }
                            on:click=press
                        >
                            "Zverejniť"
                        </button>
                        <button
                            type="button"
                            class="ws-key"
                            disabled=move || {
                                !can_press.get()
                                    || is_asked.get()
                                    || is_asked_there.get()
                                    || choosing.get().is_some()
                            }
                            on:click=move |_| {
                                trouble.set(None);
                                choosing.set(Some(Choosing::New));
                            }
                        >
                            "Naplánovať"
                        </button>
                    </div>
                </Show>
                {choose}
                <Show when=move || is_looking.get()>
                    <p role="status">{words::LOOKING}</p>
                </Show>
                // Below the key, so that the second click of a nervous finger does not answer it.
                {move || asked.get().map(|question| view! {
                    <Others
                        question
                        is_off=is_busy
                        yes=Callback::new(move |()| already())
                        no=sure
                        back=Callback::new(move |()| asked.set(None))
                        more=None
                    />
                })}
                <p class="quiet">"Zverejnili ste ho inak, napríklad ručne v aplikácii?"</p>
                <div class="keys">
                    // A text that is not saved would be lost.
                    <button
                        type="button"
                        class="ws-key"
                        disabled=move || is_busy.get() || is_changed.get() || choosing.get().is_some()
                        on:click=move |_| already()
                    >
                        "Už je tam zverejnené"
                    </button>
                </div>
                // Below the key, so that the second click of a nervous finger does not say yes.
                <Show when=move || is_asked.get()>
                    <p role="alert">
                        "K videu je otvorená pripomienka. Naozaj zverejniť túto verziu?"
                    </p>
                    <div class="keys">
                        <button type="button" class="ws-key" on:click=move |_| is_asked.set(false)>
                            "Nie, počkať"
                        </button>
                        <button type="button" class="ws-key main" on:click=move |_| publish()>
                            "Áno, zverejniť"
                        </button>
                    </div>
                </Show>
            </Show>
            {move || trouble.get().map(|words| view! { <p class="problem" role="alert">{words}</p> })}
        </section>
    }
}

/// What came of the last press.
#[component]
fn Outcome(service: Service, post: Memo<Option<api::Post>>, state: Memo<State>) -> impl IntoView {
    // While the service works on the video there is nothing for the person to do.
    let is_working = Memo::new(move |_| post.with(|p| p.as_ref().is_some_and(|p| p.is_working)));
    let meaning = move || {
        let words = words::meaning(service, state.get()).filter(|_| !is_working.get());
        words.map(|words| view! { <p>{words}</p> })
    };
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

/// The way to Google's page, where a person lets us upload.
#[component]
fn Connect(
    slug: String,
    post: Memo<Option<api::Post>>,
    /// A login is there, and nothing but its end is wrong with it.
    is_ready: Memo<bool>,
) -> impl IntoView {
    let about = move || {
        let address = post.with(|post| post.as_ref()?.account.clone());
        words::connect(address.as_deref().map(account_name))
    };
    view! {
        <Show when=move || is_ready.get()>
            <p class="problem">{words::OVER}</p>
        </Show>
        <p>{about}</p>
        <ConnectKey clip=slug purpose=Purpose::Publish label="Pripojiť YouTube" />
    }
}

/// How the clip gets to the service, where it is not just the press.
#[component]
fn How(
    service: Service,
    connection: Memo<Connection>,
    post: Memo<Option<api::Post>>,
) -> impl IntoView {
    move || {
        let words = match connection.get() {
            // The result of the last press has said it already.
            Connection::Refused(why)
                if post.with(|post| post.as_ref().is_some_and(|p| p.note.as_ref() == Some(&why))) =>
            {
                return ().into_any();
            }
            Connection::Refused(why) => return view! { <p class="problem">{why}</p> }.into_any(),
            Connection::None => {
                "Účet nie je pripojený. Zatiaľ sa dá zverejniť ručne: stiahnite video a skopírujte popis.".into()
            }
            Connection::ByHand => format!(
                "Na {} sa video nahráva ručne: stiahnite ho, skopírujte popis a zverejnite ho v aplikácii.",
                service.name(),
            ),
            Connection::Ready if post.with(|p| p.as_ref().is_some_and(|p| p.is_marked_as_ai)) => {
                format!(
                    "{} pri videu ukáže, že obsahuje obrázky vytvorené umelou inteligenciou.",
                    service.name(),
                )
            }
            Connection::Ready => return ().into_any(),
        };
        view! { <p class="quiet">{words}</p> }.into_any()
    }
}

/// For whoever publishes in the app of the service.
#[component]
fn ByHand(
    slug: String,
    service: Service,
    draft: RwSignal<Draft>,
    watched: RwSignal<Option<String>>,
    trouble: RwSignal<Option<String>>,
) -> impl IntoView {
    let address = move || {
        let version = watched.get().map(|v| format!("&v={v}")).unwrap_or_default();
        format!("/api/clips/{slug}/video?download=1{version}")
    };
    let title = service.has_title().then(|| {
        view! { <Copy label="Kopírovať názov" draft what=|text| &text.title trouble /> }
    });
    view! {
        <div class="keys">
            {title}
            <Copy label="Kopírovať popis" draft what=|text| &text.text trouble />
            <Show when=move || watched.with(Option::is_some)>
                <a class="ws-key" href=address.clone() download="">"Stiahnuť video"</a>
            </Show>
        </div>
    }
}

#[component]
fn Copy(
    label: &'static str,
    draft: RwSignal<Draft>,
    what: fn(&Text) -> &String,
    trouble: RwSignal<Option<String>>,
) -> impl IntoView {
    let is_copied = RwSignal::new(false);
    let copy = move |_| {
        spawn_local(async move {
            let text = draft.with_untracked(|draft| what(&draft.now).clone());
            let copied = JsFuture::from(window().navigator().clipboard().write_text(&text)).await;
            is_copied.set(copied.is_ok());
            if copied.is_err() {
                trouble.set(Some(
                    "Text sa nepodarilo skopírovať. Označte ho a skopírujte ručne.".into(),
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
        <button type="button" class="ws-key" on:click=copy>
            {move || if is_copied.get() { "Skopírované" } else { label }}
        </button>
    }
}
