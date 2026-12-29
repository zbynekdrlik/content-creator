//! The key that leads to Google's page, where a person lets us use an account. Each login has its
//! own.

use cc_core::api::Purpose;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::card::Unsaved;
use crate::{Told, server, words};

#[component]
pub fn ConnectKey(
    /// Where the person comes back to; empty is the overview of the numbers.
    clip: String,
    purpose: Purpose,
    label: &'static str,
) -> impl IntoView {
    let told = expect_context::<Told>();
    let is_unsaved = expect_context::<Unsaved>().is_any();
    let clip = StoredValue::new(clip);
    let is_busy = RwSignal::new(false);
    let trouble = RwSignal::new(None::<String>);
    let connect = move |_| {
        if is_busy.get_untracked() {
            return;
        }
        is_busy.set(true);
        trouble.set(None);
        spawn_local(async move {
            let answer = server::connect(&clip.get_value(), purpose).await;
            // Something may have been written meanwhile.
            let is_unsaved = is_unsaved.try_get_untracked().unwrap_or(true);
            match answer {
                Ok(address) if !is_unsaved => {
                    if window().location().assign(&address).is_ok() {
                        // For whoever comes back with the browser's own key and finds this page as
                        // it was.
                        TimeoutFuture::new(10_000).await;
                    }
                }
                Ok(_) => {}
                Err(words) => {
                    trouble.try_set(Some(words));
                    // The account may be connected by now.
                    told.load().await;
                }
            }
            is_busy.try_set(false);
        });
    };
    view! {
        <Show when=move || is_unsaved.get()>
            <p class="quiet">{words::SAVE_FIRST}</p>
        </Show>
        <div class="keys">
            <button
                type="button"
                class="ws-key main"
                disabled=move || is_busy.get() || is_unsaved.get()
                on:click=connect
            >
                {label}
            </button>
        </div>
        {move || trouble.get().map(|words| view! { <p class="problem" role="alert">{words}</p> })}
    }
}
