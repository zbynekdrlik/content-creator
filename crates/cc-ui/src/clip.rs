use cc_core::{Service, api};
use leptos::prelude::*;

use crate::Told;
use crate::card::Card;

#[component]
pub fn ClipPage(slug: String) -> impl IntoView {
    let told = expect_context::<Told>();
    let slug = StoredValue::new(slug);
    let clip = Memo::new(move |_| {
        told.clips.with(|told| {
            let mut all = told.as_ref()?.clips.iter();
            all.find(|clip| slug.with_value(|slug| clip.slug == *slug)).cloned()
        })
    });
    let is_loaded = Memo::new(move |_| told.clips.with(Option::is_some));
    // Alone these decide what is on the page: a new state must not draw the video again.
    let is_there = Memo::new(move |_| clip.with(Option::is_some));
    let is_broken = Memo::new(move |_| clip.with(|c| c.as_ref().is_some_and(|c| c.is_broken)));
    // What the person watches. Another video is not put under their hands: they are told, and have
    // to watch that one too.
    let newest = Memo::new(move |_| clip.with(|clip| clip.as_ref()?.fingerprint.clone()));
    let watched = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        if let Some(newest) = newest.get()
            && watched.with_untracked(Option::is_none)
        {
            watched.set(Some(newest));
        }
    });
    let is_new = Memo::new(move |_| watched.with(Option::is_some) && watched.get() != newest.get());
    let address = move || {
        let watched = watched.get()?;
        Some(slug.with_value(|slug| format!("/api/clips/{slug}/video?v={watched}#t=0.1")))
    };
    let title = move || clip.with(|clip| clip.as_ref().map(|clip| clip.title.clone()));

    view! {
        <a class="back" href="#/">"‹ Všetky klipy"</a>
        <Show
            when=move || is_there.get()
            fallback=move || {
                let words = if is_loaded.get() { "Tento klip tu nie je." } else { "Načítava sa…" };
                view! { <p class="quiet">{words}</p> }
            }
        >
            <h1>{title}</h1>
            <div class="one">
                <div class="watch">
                    <video class="player" src=address controls playsinline preload="metadata"></video>
                    <Show when=move || is_new.get()>
                        <p class="problem" role="alert">
                            "Video sa medzitým zmenilo. Pred zverejnením si pozrite nové."
                        </p>
                        <button
                            type="button"
                            class="ws-key"
                            on:click=move |_| watched.set(newest.get_untracked())
                        >
                            "Prehrať nové video"
                        </button>
                    </Show>
                </div>
                <div class="cards">
                    {move || {
                        if is_broken.get() {
                            view! {
                                <p class="problem">
                                    "Ku klipu chýbajú texty alebo sú poškodené, preto sa zatiaľ nedá zverejniť."
                                </p>
                            }
                                .into_any()
                        } else {
                            Service::ALL
                                .map(|service| {
                                    let post = Memo::new(move |_| clip.with(|clip| find(clip.as_ref(), service)));
                                    view! { <Card slug=slug.get_value() service post watched is_new /> }
                                })
                                .collect_view()
                                .into_any()
                        }
                    }}
                </div>
            </div>
        </Show>
    }
}

fn find(clip: Option<&api::Clip>, service: Service) -> Option<api::Post> {
    clip?.posts.iter().find(|post| post.service == service).cloned()
}
