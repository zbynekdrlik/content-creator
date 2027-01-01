//! The question before a clip goes to an account where somebody also publishes by another way: is it
//! there already? Our server knows only what it has sent itself.

use cc_core::api::Visibility;
use cc_core::{Service, Text, api};
use gloo_timers::future::TimeoutFuture;
use jiff::civil::DateTime;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::plan::this_year;
use crate::{server, words};

/// So long the keys of a new question do nothing.
const FRESH: u32 = 700;

/// What the person has pressed.
#[derive(Clone, Copy, PartialEq)]
pub enum Wanted {
    Now,
    At(DateTime),
}

/// What the person had before them at the press. This goes out and nothing that came later.
#[derive(Clone, PartialEq)]
pub struct Seen {
    pub posts: Vec<(Service, Text, Visibility)>,
    pub fingerprint: String,
    pub note: i64,
}

#[derive(Clone, PartialEq)]
pub struct Question {
    service: Service,
    pub wanted: Wanted,
    pub seen: Seen,
    /// Nothing when the list could not be read.
    videos: Option<Vec<api::Other>>,
}

/// Nothing when there is nothing to ask about.
pub async fn question(
    slug: &str,
    service: Service,
    wanted: Wanted,
    seen: &Seen,
) -> Option<Question> {
    if !service.is_asked_for_others() {
        return None;
    }
    let videos = server::others(slug, service).await.ok();
    let is_empty = videos.as_ref().is_some_and(Vec::is_empty);
    (!is_empty).then_some(Question { service, wanted, seen: seen.clone(), videos })
}

#[component]
pub fn Others(
    question: Question,
    #[prop(into)] is_off: Signal<bool>,
    /// It is there.
    yes: Callback<()>,
    /// It is not there, and goes out as the person has wanted.
    no: Callback<Question>,
    back: Callback<()>,
    /// What else there is to know about "yes".
    #[prop(optional_no_strip)]
    more: Option<&'static str>,
) -> impl IntoView {
    let Question { service, wanted, videos, .. } = question.clone();
    let year = this_year();
    let one = |video: api::Other| {
        let picture = video.picture.map(|at| {
            view! { <img src=at alt="" width="72" height="96" referrerpolicy="no-referrer" /> }
        });
        let when = video.at.map(|at| format!("Pridané {}", words::moment(at, year)));
        let text = if video.text.is_empty() { "Bez popisu".into() } else { video.text };
        let link = (!video.link.is_empty()).then(|| {
            view! {
                <a href=video.link target="_blank" rel="noopener noreferrer">
                    {words::open(service)}
                </a>
            }
        });
        view! {
            <li>
                {picture}
                <div>
                    <p class="said">{text}</p>
                    <p class="quiet">{when}</p>
                    {link}
                </div>
            </li>
        }
    };
    let told = match videos {
        Some(videos) => view! {
            <p><strong>{words::IS_IT_THERE}</strong></p>
            <ul>{videos.into_iter().map(one).collect_view()}</ul>
            <p class="quiet">{words::NOT_ALL}</p>
        }
        .into_any(),
        None => view! { <p class="problem" role="alert">{words::OTHERS_UNKNOWN}</p> }.into_any(),
    };
    let (when, label, open) = match wanted {
        Wanted::Now => (None, "Nie je tam, zverejniť", "Ešte sa nič nezverejnilo."),
        Wanted::At(at) => {
            let when = words::goes_out(&words::moment(at, year));
            (Some(when), "Nie je tam, naplánovať", "Plán ešte nie je uložený.")
        }
    };
    // It comes in the place of the form, and whoever does not see it takes it for an end.
    let place = NodeRef::<leptos::html::Div>::new();
    // Its keys come where the finger has just been, so the second click of a nervous one would answer.
    let is_fresh = RwSignal::new(true);
    spawn_local(async move {
        TimeoutFuture::new(FRESH).await;
        let _ = is_fresh.try_set(false);
    });
    let is_off = Signal::derive(move || is_off.get() || is_fresh.get());
    Effect::new(move |_| {
        if let Some(place) = place.get() {
            request_animation_frame(move || place.scroll_into_view());
        }
    });
    view! {
        <div class="others" node_ref=place>
            <p class="problem" role="alert">
                <strong>{open}</strong>
                " Najprv odpovedzte na otázku o TikToku."
            </p>
            {told}
            {more.map(|more| view! { <p class="quiet">{more}</p> })}
            {when.map(|when| view! { <p><strong>{when}</strong></p> })}
            <div class="keys">
                <button type="button" class="ws-key" disabled=is_off on:click=move |_| yes.run(())>
                    "Áno, už tam je"
                </button>
                <button type="button" class="ws-key main" disabled=is_off on:click=move |_| no.run(question.clone())>
                    {label}
                </button>
                <button type="button" class="ws-key" disabled=is_fresh on:click=move |_| back.run(())>
                    "Späť"
                </button>
            </div>
        </div>
    }
}
