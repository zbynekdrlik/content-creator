use cc_core::{NoteState, Service, State, api};
use leptos::prelude::*;

use crate::card::Card;
use crate::notes::Notes;
use crate::talk::Comments;
use crate::together::{Discard, Together};
use crate::{Told, statistics};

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
    let is_new = Memo::new(move |_| {
        watched.with(Option::is_some)
            && newest.with(Option::is_some)
            && watched.get() != newest.get()
    });
    let is_gone = Memo::new(move |_| clip.with(|c| c.as_ref().is_some_and(|c| c.is_gone)));
    let is_undecided = Memo::new(move |_| {
        let is_one = |clip: &api::Clip| clip.posts.iter().any(|post| post.state == State::Unknown);
        clip.with(|clip| clip.as_ref().is_some_and(is_one))
    });
    // Without its texts or its folder a clip has only what is still to be decided.
    let services = Memo::new(move |_| {
        let has = |clip: &api::Clip| clip.posts.iter().map(|post| post.service).collect::<Vec<_>>();
        clip.with(|clip| clip.as_ref().map(has).unwrap_or_default())
    });
    let notes = Memo::new(move |_| {
        clip.with(|clip| clip.as_ref().map(|clip| clip.notes.clone()).unwrap_or_default())
    });
    let has_open_note = Memo::new(move |_| {
        notes.with(|all| NoteState::of_all(all).is_some_and(NoteState::is_open))
    });
    // They come with the newest first.
    let newest_note = Memo::new(move |_| notes.with(|all| all.first().map_or(0, |note| note.id)));
    let stands = RwSignal::new(0);
    let is_out = Memo::new(move |_| {
        let post = clip.with(|clip| find(clip.as_ref(), Service::Youtube));
        post.is_some_and(|post| post.state == State::Published)
    });
    let is_told = RwSignal::new(false);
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
                    <Show when=move || !is_gone.get()>
                        <video
                            class="player"
                            src=address
                            controls
                            playsinline
                            preload="metadata"
                            on:timeupdate=move |event| {
                                let video: web_sys::HtmlVideoElement = event_target(&event);
                                stands.set(video.current_time() as u32);
                            }
                            on:emptied=move |_| stands.set(0)
                        ></video>
                    </Show>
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
                    <Show when=move || is_out.get()>
                        <statistics::OfClip slug=slug.get_value() is_told />
                        <Show when=move || is_told.get()>
                            <Comments slug=slug.get_value() />
                        </Show>
                    </Show>
                    <Notes slug=slug.get_value() notes is_gone watched newest stands />
                </div>
                <div class="cards">
                    {move || {
                        let words = if is_gone.get() && is_undecided.get() {
                            "Priečinok s klipom už na serveri nie je. Treba ešte rozhodnúť, či sa video zverejnilo."
                        } else if is_gone.get() {
                            "Priečinok s klipom už na serveri nie je."
                        } else {
                            "Ku klipu chýbajú texty alebo sú poškodené, preto sa zatiaľ nedá zverejniť."
                        };
                        is_broken.get().then(|| view! { <p class="problem">{words}</p> })
                    }}
                    <Together slug=slug.get_value() clip watched is_new has_open_note newest_note />
                    {move || {
                        let cards = services.get().into_iter().map(|service| {
                            let post = Memo::new(move |_| clip.with(|clip| find(clip.as_ref(), service)));
                            view! { <Card slug=slug.get_value() service post watched is_new has_open_note newest_note /> }
                        });
                        cards.collect_view()
                    }}
                    <Discard slug=slug.get_value() clip />
                </div>
            </div>
        </Show>
    }
}

fn find(clip: Option<&api::Clip>, service: Service) -> Option<api::Post> {
    clip?.posts.iter().find(|post| post.service == service).cloned()
}
