use cc_core::api;
use cc_core::plan::PlanState;
use leptos::prelude::*;

use crate::{Told, news, notes, plan, statistics, upload, words};

#[component]
pub fn List() -> impl IntoView {
    let told = expect_context::<Told>();
    view! {
        <header class="top">
            <h1>"Klipy"</h1>
            <nav>
                {upload::link()}
                {statistics::link()}
            </nav>
        </header>
        <news::Row />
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
    let year = plan::this_year();
    let services = clip.posts.into_iter().map(|post| {
        let (class, label) = words::label_of(&post);
        let plan = words::planned(&post).filter(|plan| plan.state != PlanState::Begun);
        let plan = plan.map(|plan| {
            let stopped = plan.stop.as_ref().map(|stop| words::stopped(stop, plan.is_due));
            view! {
                <span class="planned-for">{words::moment(plan.at, year)} ", " {plan.who.clone()}</span>
                {stopped.map(|words| view! { <span class="problem">{words}</span> })}
            }
        });
        view! {
            <span class="service">
                <span>{post.service.name()}</span>
                <span class=format!("label {class}")>{label}</span>
                {plan}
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
