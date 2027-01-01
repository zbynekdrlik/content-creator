//! Notifications on this device, and the page as an application on the home screen of a phone.

use leptos::prelude::*;
use wstack_push::page::{Bell, Here, Install, Trouble, Why, apple, installed};

use crate::server;

/// One for the whole page: the server is told of the device at each opening, not at each look at the
/// list.
#[derive(Clone, Copy)]
pub struct Phone {
    bell: Bell,
    install: Install,
}

impl Phone {
    pub fn new() -> Self {
        let bell = Bell::new("/sw.js", server::notify_key, server::notify_on, server::notify_off);
        Self { bell, install: Install::new() }
    }
}

const WHAT: &str =
    "Keď pribudne video, je hotová úprava alebo sa niečo zverejní, príde vám upozornenie.";

/// How it stands, in words for the person. Nothing while it is not known.
fn words(here: Here) -> Option<&'static str> {
    Some(match here {
        Here::Looking => return None,
        Here::Off | Here::Changing => WHAT,
        Here::On => "Upozornenia sú na tomto zariadení zapnuté.",
        Here::Cannot(Why::Install) => {
            "Na iPhone a iPade chodia upozornenia, až keď si stránku pridáte na plochu a otvoríte ju odtiaľ."
        }
        Here::Cannot(Why::Refused) => {
            "Prehliadač má upozornenia z tejto stránky zakázané. Povoľte ich v jeho nastaveniach a stránku otvorte znova."
        }
        Here::Cannot(Why::Unable) => {
            "Tento prehliadač upozornenia nevie ukázať. Skúste Chrome alebo Safari."
        }
    })
}

const fn trouble(trouble: Trouble) -> &'static str {
    match trouble {
        Trouble::Browser => "Prehliadač upozornenia nezapol. Skúste to o chvíľu znova.",
        Trouble::Server => "Server o tomto zariadení nevie. Skúste to o chvíľu znova.",
    }
}

#[component]
pub fn Row() -> impl IntoView {
    let Phone { bell, install } = expect_context();
    let here = bell.here();
    let key = move || {
        let (label, class) = match here.get() {
            Here::Off => ("Zapnúť upozornenia", "ws-key main"),
            Here::On => ("Vypnúť upozornenia", "ws-key"),
            Here::Changing => ("Chvíľu…", "ws-key"),
            Here::Looking | Here::Cannot(_) => return None,
        };
        let is_off = here.get() == Here::Changing;
        Some(view! {
            <button type="button" class=class disabled=is_off on:click=move |_| bell.press()>
                {label}
            </button>
        })
    };
    let offer = move || {
        install.offered().then(|| {
            view! {
                <button type="button" class="ws-key" on:click=move |_| install.press()>
                    "Pridať appku na plochu"
                </button>
            }
        })
    };
    let steps = (!installed()).then(|| {
        let steps = if apple() {
            [
                "Otvorte túto stránku v Safari.",
                "Ťuknite na Zdieľať (štvorček so šípkou hore).",
                "Vyberte „Pridať na plochu“ a potvrďte.",
                "Otvorte Klipy z plochy, prihláste sa a zapnite upozornenia.",
            ]
        } else {
            [
                "Otvorte túto stránku v prehliadači Chrome.",
                "Vpravo hore ťuknite na tri bodky.",
                "Vyberte „Pridať na plochu“ alebo „Nainštalovať aplikáciu“ a potvrďte.",
                "Otvorte Klipy z plochy a zapnite upozornenia.",
            ]
        };
        let steps = steps.map(|step| view! { <li>{step}</li> });
        view! {
            <details>
                <summary>"Ako mať Klipy v mobile ako appku"</summary>
                <ol>{steps.collect_view()}</ol>
            </details>
        }
    });
    view! {
        <section class="card phone" aria-label="Upozornenia">
            <p class:quiet=move || !matches!(here.get(), Here::Cannot(_))>
                {move || words(here.get())}
            </p>
            {move || bell.trouble().get().map(|t| view! { <p class="problem" role="alert">{trouble(t)}</p> })}
            <div class="keys">{key} {offer}</div>
            {steps}
        </section>
    }
}
