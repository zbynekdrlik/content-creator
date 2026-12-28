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
                <video
                    class="player"
                    src=slug.with_value(|slug| format!("/api/clips/{slug}/video#t=0.1"))
                    controls
                    playsinline
                    preload="metadata"
                ></video>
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
                                    view! { <Card slug=slug.get_value() service post /> }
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
