//! The part of a card where a person chooses when the clip goes out, and sees what is planned.

use cc_core::api;
use cc_core::plan::{PlanState, WrongTime};
use jiff::civil::DateTime;
use leptos::prelude::*;
use leptos::wasm_bindgen::JsValue;

use crate::words;

/// The time on the wall in Bratislava, also when this phone is somewhere else.
pub fn now() -> Option<DateTime> {
    let zone = js_sys::Object::new();
    js_sys::Reflect::set(&zone, &"timeZone".into(), &"Europe/Bratislava".into()).ok()?;
    // Sweden writes "2026-12-29 19:00:00".
    let now = js_sys::Date::new_0().to_locale_string("sv-SE", &JsValue::from(zone));
    String::from(now).replace(' ', "T").parse().ok()
}

/// Which year is not told, because everybody knows it.
pub fn this_year() -> i16 {
    now().map_or(0, DateTime::year)
}

/// What the time is chosen for.
#[derive(Clone, Copy, PartialEq)]
pub enum Choosing {
    New,
    /// This plan, as the person sees it. When somebody else moves it, it is another one.
    Move(i64),
}

/// The day and the time, and the whole sentence before the person confirms it.
#[component]
pub fn Choose(
    /// Of the fields, where more than one can be on the page.
    key: &'static str,
    choosing: Choosing,
    /// Where the fields begin.
    from: Option<DateTime>,
    has_open_note: Memo<bool>,
    /// The id of the newest one on the page.
    newest_note: Memo<i64>,
    #[prop(into)] is_off: Signal<bool>,
    confirm: Callback<DateTime>,
    back: Callback<()>,
) -> impl IntoView {
    let today = now();
    let begin = from.or(today);
    let day = RwSignal::new(begin.map(|at| at.date().to_string()).unwrap_or_default());
    let time = RwSignal::new(from.map(words::time_of).unwrap_or_default());
    let at = Memo::new(move |_| format!("{}T{}", day.get(), time.get()).parse::<DateTime>().ok());
    // Whether it is still ahead; the server looks once more.
    let is_past = move || at.get().zip(now()).is_some_and(|(at, now)| at <= now);
    let told = move || match at.get() {
        None => view! { <p class="quiet">"Vyberte deň a čas."</p> }.into_any(),
        Some(_) if is_past() => {
            view! { <p class="problem">{WrongTime::Past.words()}</p> }.into_any()
        }
        Some(at) => {
            let when = words::moment(at, this_year());
            view! {
                <p><strong>{words::goes_out(&when)}</strong></p>
                <p class="quiet">{words::SOME_MINUTES}</p>
            }
            .into_any()
        }
    };
    // The same question as before a press. It is about this time and the notes that are there.
    let is_asked = RwSignal::new(false);
    Effect::new(move |_| {
        if !has_open_note.get() {
            is_asked.set(false);
        }
    });
    Effect::new(move |_| {
        at.track();
        newest_note.track();
        is_asked.set(false);
    });
    let sure = move || {
        if let Some(at) = at.get_untracked() {
            confirm.run(at);
        }
    };
    let press = move |_| {
        if choosing == Choosing::New && has_open_note.get_untracked() {
            is_asked.set(true);
        } else {
            sure();
        }
    };
    let label = match choosing {
        Choosing::New => "Potvrdiť plán",
        Choosing::Move(_) => "Potvrdiť nový čas",
    };
    let (day_id, time_id) = (format!("plan-day-{key}"), format!("plan-time-{key}"));
    let least = today.map(|now| now.date().to_string());
    view! {
        <div class="plan">
            <div class="when">
                <label for=day_id.clone()>"Deň"</label>
                <label for=time_id.clone()>"Čas na Slovensku"</label>
                <input
                    id=day_id
                    type="date"
                    disabled=is_off
                    min=least
                    prop:value=move || day.get()
                    on:input:target=move |event| day.set(event.target().value())
                />
                <input
                    id=time_id
                    type="time"
                    disabled=is_off
                    prop:value=move || time.get()
                    on:input:target=move |event| time.set(event.target().value())
                />
            </div>
            <div class="told-plan" aria-live="polite">{told}</div>
            <div class="keys">
                <button type="button" class="ws-key" on:click=move |_| back.run(())>
                    "Späť"
                </button>
                <button
                    type="button"
                    class="ws-key main"
                    disabled=move || {
                        is_off.get() || is_asked.get() || at.get().is_none() || is_past()
                    }
                    on:click=press
                >
                    {label}
                </button>
            </div>
            // Below the key, so that the second click of a nervous finger does not say yes.
            <Show when=move || is_asked.get()>
                <p role="alert">
                    "K videu je otvorená pripomienka. Naozaj naplánovať túto verziu?"
                </p>
                <div class="keys">
                    <button type="button" class="ws-key" on:click=move |_| is_asked.set(false)>
                        "Nie, počkať"
                    </button>
                    <button
                        type="button"
                        class="ws-key main"
                        disabled=is_off
                        on:click=move |_| sure()
                    >
                        "Áno, naplánovať"
                    </button>
                </div>
            </Show>
        </div>
    }
}

/// What is planned, or what came of it.
#[component]
pub fn Told(
    plan: Memo<Option<api::Plan>>,
    /// Nothing stands in the way of another try.
    can_press: Memo<bool>,
) -> impl IntoView {
    move || {
        let plan = plan.get()?;
        let year = this_year();
        let who = view! { <p class="quiet">"Kto plánoval: " {plan.who.clone()}</p> };
        Some(match plan.state {
            PlanState::Waiting => {
                let told = match &plan.stop {
                    None => view! {
                        <p><strong>{words::goes_out(&words::moment(plan.at, year))}</strong></p>
                        <p class="quiet">{words::SOME_MINUTES}</p>
                    }
                    .into_any(),
                    Some(stop) => view! {
                        <p>{words::was_for(plan.at, year)}</p>
                        <p class="problem">{stop.words()} " " {stop.advice(plan.is_due)}</p>
                    }
                    .into_any(),
                };
                view! { {told} {who} }.into_any()
            }
            PlanState::Missed => {
                let told = words::missed(&plan, year);
                view! {
                    <p class="problem">{told}</p>
                    {move || can_press.get().then(|| view! { <p>{words::AFTER_MISSED}</p> })}
                    {who}
                }
                .into_any()
            }
            PlanState::Begun => {
                view! { <p class="quiet">{words::was_planned(&plan, year)}</p> {who} }.into_any()
            }
        })
    }
}
