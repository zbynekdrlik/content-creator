//! Where a person brings a video of their own.

use cc_core::api::{BeginUpload, Stage, Upload};
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use web_sys::{File, HtmlInputElement};

use crate::server;

pub const ADDRESS: &str = "#pridat";

pub fn link() -> impl IntoView {
    view! { <a class="ws-key" href=ADDRESS>"Pridať video"</a> }
}

/// Cloudflare takes 100 MB at most, and after a break only one part comes again.
const PART: u64 = 8 << 20;
/// So often a part is tried before the person is told, some minutes in all.
const TRIES: u32 = 40;

#[derive(Clone, PartialEq)]
enum Far {
    /// The person writes.
    Not,
    /// So many of a hundred parts are there.
    Coming(u32),
    /// The connection is broken, and it is tried again.
    Broken(u32),
    Working,
}

/// Sends the rest of the file from `upload.there`, and goes on after a break.
async fn send(file: &File, mut upload: Upload, far: RwSignal<Far>) -> Result<Upload, String> {
    let size = file.size() as u64;
    let of_hundred = |there: u64| u32::try_from(there * 100 / size.max(1)).unwrap_or(100);
    let mut tries = 0;
    while upload.stage == Stage::Coming && upload.there < size {
        let from = upload.there;
        let to = size.min(from + PART);
        let part = file.slice_with_f64_and_f64(from as f64, to as f64);
        let part = part.map_err(|_| "Súbor sa nedá prečítať.".to_owned())?;
        match server::put_part(&upload.id, from, part).await {
            Ok(now) => {
                (upload, tries) = (now, 0);
                far.set(Far::Coming(of_hundred(upload.there)));
            }
            Err(words) => {
                tries += 1;
                if tries > TRIES {
                    return Err(words);
                }
                far.set(Far::Broken(of_hundred(from)));
                TimeoutFuture::new(1000 * tries.min(10)).await;
                // It may have arrived although the answer has not.
                if let Ok(now) = server::upload(&upload.id).await {
                    upload = now;
                }
            }
        }
    }
    Ok(upload)
}

/// Until the server has made a clip of it, and says its slug.
async fn made(mut upload: Upload) -> Result<String, String> {
    let mut silent = 0;
    loop {
        match upload.stage {
            Stage::Done(slug) => return Ok(slug),
            Stage::Failed(words) => return Err(words),
            Stage::Coming | Stage::Working => {}
        }
        TimeoutFuture::new(1500).await;
        match server::upload(&upload.id).await {
            Ok(now) => (upload, silent) = (now, 0),
            Err(words) => {
                silent += 1;
                if silent > TRIES {
                    return Err(words);
                }
                upload.stage = Stage::Working;
            }
        }
    }
}

#[component]
pub fn UploadPage() -> impl IntoView {
    let (title, text) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let made_with_ai = RwSignal::new(false);
    let file = RwSignal::new_local(None::<File>);
    let far = RwSignal::new(Far::Not);
    let trouble = RwSignal::new(None::<String>);
    let is_busy = Memo::new(move |_| far.get() != Far::Not);
    let is_whole = move || {
        file.with(Option::is_some)
            && title.with(|title| !title.trim().is_empty())
            && text.with(|text| !text.trim().is_empty())
    };
    // The page may be left meanwhile, and then nobody is led anywhere.
    let begin = move |_| {
        let Some(file) = file.get_untracked().filter(|_| !is_busy.get_untracked()) else { return };
        trouble.set(None);
        far.set(Far::Coming(0));
        let what = BeginUpload {
            title: title.get_untracked(),
            text: text.get_untracked(),
            made_with_ai: made_with_ai.get_untracked(),
            size: file.size() as u64,
        };
        spawn_local(async move {
            let done = async {
                let upload = server::begin_upload(&what).await?;
                let upload = send(&file, upload, far).await?;
                far.set(Far::Working);
                made(upload).await
            };
            let done = done.await;
            // Whoever has gone to another part of the page is not called back.
            if far.is_disposed() {
                return;
            }
            match done {
                Ok(slug) => {
                    let _ = window().location().set_hash(&format!("/{slug}"));
                }
                Err(words) => {
                    trouble.set(Some(words));
                    far.set(Far::Not);
                }
            }
        });
    };
    let told = move || {
        let (words, part) = match far.get() {
            Far::Not => return None,
            Far::Coming(part) => (format!("Nahráva sa… {part} %"), Some(part)),
            Far::Broken(part) => {
                (format!("Spojenie vypadlo, skúša sa znova… {part} %"), Some(part))
            }
            Far::Working => {
                ("Video je nahraté, pripravuje sa. Môže to trvať niekoľko minút.".into(), None)
            }
        };
        let stay = part.map(|_| view! { <p class="quiet">"Nechajte túto stránku otvorenú."</p> });
        Some(view! {
            <p>{words}</p>
            <progress max="100" value=part.map(|part| part.to_string()) aria-label="Nahrávanie"></progress>
            {stay}
        })
    };

    view! {
        <a class="back" href="#/">"‹ Všetky klipy"</a>
        <h1>"Pridať video"</h1>
        <section class="card bring" aria-label="Pridať video">
            <label for="bring-file">"Video na výšku, najviac 3 minúty a 1 GB"</label>
            <input
                id="bring-file"
                type="file"
                accept="video/*"
                disabled=is_busy
                on:change:target=move |event| {
                    let input: HtmlInputElement = event.target();
                    file.set(input.files().and_then(|files| files.get(0)));
                    trouble.set(None);
                }
            />
            <label for="bring-title">"Názov"</label>
            <input
                id="bring-title"
                type="text"
                maxlength="100"
                readonly=is_busy
                prop:value=move || title.get()
                on:input:target=move |event| title.set(event.target().value())
            />
            <label for="bring-text">"Popis pre všetky siete"</label>
            <textarea
                id="bring-text"
                rows="5"
                readonly=is_busy
                prop:value=move || text.get()
                on:input:target=move |event| text.set(event.target().value())
            ></textarea>
            <p class="quiet">"Pre jednotlivé siete ho potom môžete upraviť. Zatiaľ sa nič nezverejní."</p>
            <label class="tick">
                <input
                    type="checkbox"
                    disabled=is_busy
                    prop:checked=move || made_with_ai.get()
                    on:change:target=move |event| made_with_ai.set(event.target().checked())
                />
                "Sú v ňom obrázky vytvorené umelou inteligenciou"
            </label>
            <div class="result" role="status">{told}</div>
            {move || trouble.get().map(|words| view! { <p class="problem" role="alert">{words}</p> })}
            <div class="keys">
                <button
                    type="button"
                    class="ws-key main"
                    disabled=move || is_busy.get() || !is_whole()
                    on:click=begin
                >
                    "Nahrať video"
                </button>
            </div>
        </section>
    }
}
