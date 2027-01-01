//! The page: a list of clips, one clip with its video and a card for each service, and the numbers of
//! all clips.

mod card;
mod clip;
mod connect;
mod early;
mod list;
mod news;
mod notes;
mod others;
mod plan;
mod server;
mod statistics;
mod talk;
mod together;
mod upload;
mod words;

use cc_core::api::{self, Purpose, Returned};
use leptos::prelude::*;
use leptos::wasm_bindgen::JsValue;

/// What the server told last, for every part of the page.
#[derive(Clone, Copy)]
struct Told {
    clips: RwSignal<Option<api::Clips>>,
    /// Why there is nothing newer.
    trouble: RwSignal<Option<String>>,
}

impl Told {
    async fn load(self) {
        match server::clips().await {
            Ok(clips) => {
                self.trouble.set(None);
                self.clips.set(Some(clips));
            }
            Err(error) => self.trouble.set(Some(error)),
        }
    }

    /// The server answered with the clip as it is now.
    fn put(self, new: api::Clip) {
        self.clips.update(|clips| {
            let all = clips.iter_mut().flat_map(|clips| &mut clips.clips);
            if let Some(old) = all.into_iter().find(|clip| clip.slug == new.slug) {
                *old = new;
            }
        });
    }
}

/// `#/<slug>` is a clip, the others are in [`place`]. So the phone's own key "back" works.
fn slug_in_address() -> Option<String> {
    let hash = window().location().hash().unwrap_or_default();
    hash.strip_prefix("#/").filter(|slug| !slug.is_empty()).map(Into::into)
}

/// What the address asks for.
#[derive(Clone, PartialEq)]
enum Place {
    List,
    Overview,
    Upload,
    Clip(String),
}

fn place() -> Place {
    match (slug_in_address(), window().location().hash().unwrap_or_default().as_str()) {
        (Some(slug), _) => Place::Clip(slug),
        (None, api::OVERVIEW) => Place::Overview,
        (None, upload::ADDRESS) => Place::Upload,
        (None, _) => Place::List,
    }
}

/// What came of connecting YouTube, when the server has just led the person back with it. It is told
/// once: the address is without it afterwards.
fn returned() -> Option<(Purpose, Returned)> {
    let location = window().location();
    let search = location.search().ok().filter(|search| !search.is_empty())?;
    let clean = format!("/{}", location.hash().unwrap_or_default());
    if let Ok(history) = window().history() {
        let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(&clean));
    }
    let (purpose, key) = search.strip_prefix('?')?.split_once('=')?;
    let all = [Purpose::Publish, Purpose::Read, Purpose::Comment];
    let purpose = all.into_iter().find(|one| one.key() == purpose)?;
    Some((purpose, Returned::from_key(key)?))
}

#[component]
fn Page() -> impl IntoView {
    let told = Told { clips: RwSignal::new(None), trouble: RwSignal::new(None) };
    provide_context(told);
    provide_context(card::Unsaved::new());
    provide_context(talk::Drafts::default());
    provide_context(news::Phone::new());
    leptos::task::spawn_local(server::follow(move || told.load()));

    let version = RwSignal::new(String::new());
    leptos::task::spawn_local(async move {
        if let Ok(status) = server::status().await {
            version.set(format!("v{}", status.version));
        }
    });

    let came = RwSignal::new(returned());
    let address = RwSignal::new(place());
    let _ = window_event_listener(leptos::ev::hashchange, move |_| {
        address.set(place());
        came.set(None);
        window().scroll_to_with_x_and_y(0.0, 0.0);
    });
    let who = move || told.clips.with(|clips| clips.as_ref().map(|clips| clips.who.clone()));
    let trouble = move || {
        // An installed page has no such key of the browser.
        let again = move |_| {
            let _ = window().location().reload();
        };
        told.trouble.get().map(|words| {
            view! {
                <div class="trouble">
                    <p role="alert">{words}</p>
                    <button type="button" class="ws-key" on:click=again>"Načítať znova"</button>
                </div>
            }
        })
    };

    let came = move || {
        came.get().map(|(purpose, came)| {
            let class = if came.is_good() { "came good" } else { "came" };
            view! { <p class=class role="status">{came.words_of(purpose)}</p> }
        })
    };

    view! {
        {trouble}
        <main>
            {came}
            {move || match address.get() {
                Place::Overview => view! { <statistics::Overview /> }.into_any(),
                Place::Upload => view! { <upload::UploadPage /> }.into_any(),
                Place::Clip(slug) => view! { <clip::ClipPage slug /> }.into_any(),
                Place::List => view! { <list::List /> }.into_any(),
            }}
        </main>
        <footer>
            <span>{who}</span>
            <span class="version">{version}</span>
        </footer>
    }
}

fn main() {
    console_error_panic_hook::set_once();
    wstack_look::page::look();
    mount_to_body(Page);
}
