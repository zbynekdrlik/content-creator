//! The numbers of a clip on YouTube, and the overview that compares all clips.

use cc_core::api::{OVERVIEW, Purpose, Visibility};
use cc_core::stats::{
    ClipNumbers, Counted, Login, Measure, Numbers, Reader, Seen, Span, Statistics,
};
use gloo_timers::future::TimeoutFuture;
use jiff::civil::Date;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::connect::ConnectKey;
use crate::{server, words};

/// So long before the page asks again for what is just being read.
const AGAIN: u32 = 3_000;

type Answered = RwSignal<Option<Result<Statistics, String>>>;

/// Asks until nothing is being read any more, or the page is gone.
fn load(clip: Option<String>) -> Answered {
    let told = RwSignal::new(None);
    spawn_local(async move {
        loop {
            let answer = server::statistics(clip.as_deref()).await;
            let is_reading = answer.as_ref().is_ok_and(|told| told.is_reading);
            if told.try_set(Some(answer)).is_some() || !is_reading {
                return;
            }
            TimeoutFuture::new(AGAIN).await;
        }
    });
    told
}

/// Keys of which one is on.
#[component]
fn Choice<T: Copy + PartialEq + Send + Sync + 'static>(
    name: &'static str,
    all: &'static [T],
    words: fn(T) -> &'static str,
    chosen: RwSignal<T>,
) -> impl IntoView {
    let keys = all.iter().map(|one| {
        let one = *one;
        let is_on = move || chosen.get() == one;
        view! {
            <button
                type="button"
                class="ws-key"
                class:ws-on=is_on
                aria-pressed=move || is_on().to_string()
                on:click=move |_| chosen.set(one)
            >
                {words(one)}
            </button>
        }
    });
    view! { <div class="choice" role="group" aria-label=name>{keys.collect_view()}</div> }
}

/// Whose numbers these are, and the way to connect them.
#[component]
fn Who(reader: Reader, deletion: Option<Date>, clip: String) -> impl IntoView {
    let channel = reader.channel.clone().map(|name| {
        view! { <p class="quiet">{format!("Kanál na YouTube: {name}")}</p> }
    });
    let why = match reader.login {
        Login::Ready => return channel.into_any(),
        Login::None => view! { <p>"Štatistiky ešte nie sú pripojené."</p> }.into_any(),
        Login::Refused(why) => view! { <p class="problem">{why}</p> }.into_any(),
    };
    let key = reader.can_connect.then(|| {
        view! {
            <p>{words::CONNECT_NUMBERS}</p>
            <ConnectKey clip purpose=Purpose::Read label="Pripojiť štatistiky" />
        }
    });
    let deletion = deletion.map(|on| view! { <p class="problem">{words::deletion(on)}</p> });
    view! { {why} {deletion} {key} }.into_any()
}

/// Under the video of a clip that is out.
#[component]
pub fn OfClip(
    slug: String,
    /// Turns true as soon as the numbers have been asked for: the comments come after them.
    is_told: RwSignal<bool>,
) -> impl IntoView {
    let told = load(Some(slug.clone()));
    Effect::new(move |_| {
        if told.with(Option::is_some) {
            is_told.set(true);
        }
    });
    let (span, measure) = (RwSignal::new(Span::default()), RwSignal::new(Measure::Views));
    let body = move || match told.get() {
        None => view! { <p class="quiet">"Načítava sa…"</p> }.into_any(),
        Some(Err(words)) => view! { <p class="problem">{words}</p> }.into_any(),
        Some(Ok(Statistics { reader, is_reading, last, deletion, mut clips })) => {
            let is_ready = reader.login == Login::Ready;
            let has_channel = reader.channel.clone();
            let can_connect = reader.can_connect;
            let clip = clips.pop().filter(|_| is_ready).map(|clip| {
                view! {
                    <Clip clip last span measure is_reading channel=has_channel can_connect />
                }
            });
            view! { <Who reader deletion clip=slug.clone() /> {clip} }.into_any()
        }
    };
    view! {
        <section class="card numbers" aria-label="Štatistiky">
            <header>
                <h2>"Štatistiky"</h2>
                <span class="quiet">"YouTube"</span>
            </header>
            {body}
        </section>
    }
}

#[component]
fn Clip(
    clip: ClipNumbers,
    last: Option<Date>,
    span: RwSignal<Span>,
    measure: RwSignal<Measure>,
    is_reading: bool,
    channel: Option<String>,
    can_connect: bool,
) -> impl IntoView {
    let trouble = clip.trouble.map(|words| view! { <p class="problem">{words}</p> });
    let Seen::Counted(counted) = clip.seen else {
        let is_other = matches!(clip.seen, Seen::OtherChannel(_));
        let words = words::seen(&clip.seen, channel.as_deref(), is_reading);
        let words = words.filter(|_| trouble.is_none() || is_other);
        let key = (is_other && can_connect).then(|| {
            view! { <ConnectKey clip=clip.slug purpose=Purpose::Read label="Pripojiť iný kanál" /> }
        });
        let class = if is_other { "problem" } else { "" };
        return view! { {words.map(|words| view! { <p class=class>{words}</p> })} {trouble} {key} }
            .into_any();
    };
    let read = clip.read.as_deref().map(words::when_of);
    let since = Some(counted.since);
    let counted = StoredValue::new(counted);
    let numbers = Memo::new(move |_| counted.with_value(|all| span.get().numbers(all, last)));
    let tiles = Measure::ALL.map(|one| {
        let is_on = move || measure.get() == one;
        view! {
            <button
                type="button"
                class="tile"
                class:on=is_on
                aria-pressed=move || is_on().to_string()
                on:click=move |_| measure.set(one)
            >
                <span>{one.name()}</span>
                <strong>{move || words::measured(one, numbers.with(|all| all.get(one)))}</strong>
            </button>
        }
    });
    let is_private = counted.with_value(|all| all.visibility == Visibility::Private);
    let is_missing =
        move || Measure::ALL.iter().any(|one| numbers.with(|all| all.get(*one)).is_none());
    view! {
        {is_private.then_some(view! { <p>"Video je na YouTube súkromné, verejnosť ho nevidí."</p> })}
        <Choice name="Za aký čas" all=&Span::ALL words=Span::name chosen=span />
        <div class="tiles">{tiles.collect_view()}</div>
        <Show when=is_missing>
            <p class="quiet">"Pomlčka znamená, že YouTube toto číslo nedal."</p>
        </Show>
        <Days counted last span measure />
        {trouble}
        <p class="quiet">{move || words::about_numbers(span.get(), read.as_deref(), last, since)}</p>
    }
    .into_any()
}

/// A bar for each day, and the same as a table.
#[component]
fn Days(
    counted: StoredValue<Counted>,
    last: Option<Date>,
    span: RwSignal<Span>,
    measure: RwSignal<Measure>,
) -> impl IntoView {
    let days = Memo::new(move |_| {
        let days = counted.with_value(|all| span.get().days(all, last));
        let measure = measure.get();
        let value = |numbers: Option<Numbers>| numbers.and_then(|numbers| numbers.get(measure));
        days.into_iter().map(|(date, numbers)| (date, value(numbers))).collect::<Vec<_>>()
    });
    // The day under the finger.
    let touched = RwSignal::new(None::<Date>);
    let told = move || {
        let day = touched.get()?;
        let value = days.with(|days| days.iter().find(|(date, _)| *date == day).copied())?.1;
        Some(match value {
            Some(value) => {
                format!("{}: {}", words::day(day), words::measured(measure.get(), Some(value)))
            }
            None => format!("{}: YouTube číslo nedal", words::day(day)),
        })
    };
    let told = move || told().unwrap_or_else(|| "Ťuknite na stĺpec a uvidíte číslo za deň.".into());
    let most = Memo::new(move |_| {
        days.with(|days| days.iter().filter_map(|(_, value)| *value).max().unwrap_or(0))
    });
    let bars = move || {
        let most = most.get().max(1) as f64;
        let bar = |(date, value): (Date, Option<i64>)| {
            let high = value.map_or(0.0, |value| value.max(0) as f64 / most * 100.0);
            view! {
                <span
                    class="day"
                    class:none=value.is_none()
                    class:on=move || touched.get() == Some(date)
                    on:click=move |_| touched.set(Some(date))
                    on:pointerenter=move |_| touched.set(Some(date))
                >
                    <span style:height=format!("{high:.1}%")></span>
                </span>
            }
        };
        days.get().into_iter().map(bar).collect_view()
    };
    // The newest days are what a person looks for first.
    let place = NodeRef::<leptos::html::Div>::new();
    Effect::new(move |_| {
        days.track();
        if let Some(place) = place.get() {
            place.set_scroll_left(place.scroll_width());
        }
    });
    let about = move || {
        format!("{} po dňoch, najviac {} za deň", measure.get().name(), {
            words::measured(measure.get(), Some(most.get()))
        })
    };
    let end = move |is_last: bool| {
        let date = days.with(|days| if is_last { days.last() } else { days.first() }.map(|d| d.0));
        date.map(words::day)
    };
    let rows = move || {
        let row = |(date, value)| {
            let value = words::measured(measure.get(), value);
            view! { <tr><th scope="row">{words::day(date)}</th><td>{value}</td></tr> }
        };
        days.get().into_iter().rev().map(row).collect_view()
    };
    view! {
        <Show
            when=move || !days.with(Vec::is_empty)
            fallback=|| view! { <p class="quiet">"Čísla po dňoch YouTube ešte nedal."</p> }
        >
            <p class="told" role="status">{told}</p>
            <div class="chart">
                <p class="most">{move || words::measured(measure.get(), Some(most.get()))}</p>
                <div class="bars" node_ref=place role="img" aria-label=about>{bars}</div>
                <p class="ends"><span>{move || end(false)}</span><span>{move || end(true)}</span></p>
            </div>
            <details>
                <summary>"Tabuľka po dňoch"</summary>
                <table>
                    <thead>
                        <tr><th scope="col">"Deň"</th><th scope="col">{move || measure.get().name()}</th></tr>
                    </thead>
                    <tbody>{rows}</tbody>
                </table>
            </details>
        </Show>
    }
}

/// All clips that are out, side by side.
#[component]
pub fn Overview() -> impl IntoView {
    let told = load(None);
    let (span, measure) = (RwSignal::new(Span::default()), RwSignal::new(Measure::Views));
    let body = move || {
        match told.get() {
        None => view! { <p class="quiet">"Načítava sa…"</p> }.into_any(),
        Some(Err(words)) => view! { <p class="problem">{words}</p> }.into_any(),
        Some(Ok(told)) if told.reader.login != Login::Ready => {
            view! { <section class="card"><Who reader=told.reader deletion=told.deletion clip=String::new() /></section> }
                .into_any()
        }
        Some(Ok(told)) if told.clips.is_empty() => view! {
            <Who reader=told.reader deletion=told.deletion clip=String::new() />
            <p class="quiet">"Na YouTube sme zatiaľ nezverejnili žiadny klip."</p>
        }
        .into_any(),
        Some(Ok(Statistics { reader, is_reading, last, deletion, clips })) => {
            let channel = reader.channel.clone();
            let read = clips.iter().filter_map(|clip| clip.read.clone()).min();
            let read = read.as_deref().map(words::when_of);
            let clips = StoredValue::new(clips);
            let lines = move || {
                let (span, measure) = (span.get(), measure.get());
                let mut lines: Vec<(ClipNumbers, Option<Numbers>)> = clips
                    .get_value()
                    .into_iter()
                    .map(|clip| {
                        let numbers = match &clip.seen {
                            Seen::Counted(counted) => Some(span.numbers(counted, last)),
                            _ => None,
                        };
                        (clip, numbers)
                    })
                    .collect();
                let value = |numbers: &Option<Numbers>| numbers.and_then(|all| all.get(measure));
                // The most first, and those without a number at the end.
                lines.sort_by_key(|(_, numbers)| std::cmp::Reverse(value(numbers)));
                let most = lines.first().and_then(|(_, numbers)| value(numbers)).unwrap_or(0);
                let line = |(clip, numbers)| {
                    let channel = channel.clone();
                    view! { <li><Line clip numbers measure most channel is_reading /></li> }
                };
                lines.into_iter().map(line).collect_view()
            };
            view! {
                <Who reader deletion clip=String::new() />
                <Choice name="Za aký čas" all=&Span::ALL words=Span::name chosen=span />
                <Choice name="Čo porovnať" all=&Measure::ALL words=Measure::name chosen=measure />
                <p class="quiet">{move || words::about_numbers(span.get(), read.as_deref(), last, None)}</p>
                <ol class="compared">{lines}</ol>
            }
            .into_any()
        }
    }
    };
    view! {
        <a class="back" href="#/">"‹ Všetky klipy"</a>
        <h1>"Štatistiky na YouTube"</h1>
        <div class="overview">{body}</div>
    }
}

#[component]
fn Line(
    clip: ClipNumbers,
    numbers: Option<Numbers>,
    measure: Measure,
    /// Of the first clip.
    most: i64,
    channel: Option<String>,
    is_reading: bool,
) -> impl IntoView {
    let title = if clip.is_there {
        view! { <a href=format!("#/{}", clip.slug)>{clip.title}</a> }.into_any()
    } else if let Some(link) = clip.link {
        view! { <a href=link target="_blank" rel="noopener noreferrer">{clip.title}</a> }.into_any()
    } else {
        clip.title.into_any()
    };
    let trouble = clip.trouble.map(|words| view! { <p class="quiet">{words}</p> });
    let Some(numbers) = numbers else {
        let words = words::seen(&clip.seen, channel.as_deref(), is_reading);
        let words = words.filter(|_| trouble.is_none());
        return view! {
            <h2>{title}</h2>
            {words.map(|words| view! { <p>{words}</p> })}
            {trouble}
        }
        .into_any();
    };
    let value = numbers.get(measure);
    let wide = value.map_or(0.0, |value| value.max(0) as f64 / most.max(1) as f64 * 100.0);
    let rest = Measure::ALL.into_iter().filter(|one| *one != measure).map(|one| {
        view! { <span>{format!("{}: {}", one.name(), words::measured(one, numbers.get(one)))}</span> }
    });
    view! {
        <h2>{title}</h2>
        <p class="value">
            <strong>{words::measured(measure, value)}</strong>
            <span class="bar"><span style:width=format!("{wide:.1}%")></span></span>
        </p>
        <p class="rest">{rest.collect_view()}</p>
        {trouble}
    }
    .into_any()
}

/// The way from the list to the overview.
pub fn link() -> impl IntoView {
    view! { <a class="ws-key" href=OVERVIEW>"Štatistiky"</a> }
}
