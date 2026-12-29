use cc_core::api::{self, Connection};
use leptos::prelude::*;

use crate::{Told, notes, statistics, words};

#[component]
pub fn List() -> impl IntoView {
    let told = expect_context::<Told>();
    view! {
        <header class="top">
            <h1>"Klipy"</h1>
            {statistics::link()}
        </header>
        {move || match told.clips.get() {
            None => view! { <p class="quiet">"Načítava sa…"</p> }.into_any(),
            Some(told) if told.clips.is_empty() => {
                view! { <p class="quiet">"Zatiaľ tu nie je žiadny klip."</p> }.into_any()
            }
            Some(told) => {
                let clips = told.clips.into_iter().map(|clip| view! { <li><Line clip /></li> });
                view! { <ul class="clips">{clips.collect_view()}</ul> }.into_any()
            }
        }}
    }
}

#[component]
fn Line(clip: api::Clip) -> impl IntoView {
    let services = clip.posts.into_iter().map(|post| {
        view! {
            <span class="service">
                <span>{post.service.name()}</span>
                <span class=format!("label {}", post.state.key())>
                    {words::label(post.service, post.state, post.connection == Connection::ByHand)}
                </span>
            </span>
        }
    });
    let notes = notes::label(&clip.notes);
    // A phone shows no picture of a video before it plays, unless it is asked for a moment of it.
    let version = clip.fingerprint.map(|v| format!("?v={v}")).unwrap_or_default();
    let picture = format!("/api/clips/{}/video{version}#t=1", clip.slug);
    let picture = (!clip.is_gone).then_some(picture);
    view! {
        <a class="clip" href=format!("#/{}", clip.slug)>
            <video src=picture preload="metadata" muted playsinline tabindex="-1" aria-hidden="true"></video>
            <span class="about">
                <strong>{clip.title}</strong>
                {services.collect_view()}
                {notes}
                {clip.is_gone.then_some(view! { <span class="problem">"Priečinok s klipom už na serveri nie je."</span> })}
                {(clip.is_broken && !clip.is_gone).then_some(view! { <span class="problem">"Chýbajú texty ku klipu."</span> })}
            </span>
        </a>
    }
}
