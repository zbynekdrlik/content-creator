//! What a person can say only after some time.

use std::time::Duration;

use leptos::prelude::*;

/// The time of the day at which so many seconds are over, and nothing as soon as they are.
pub fn until(wait: Memo<u32>) -> RwSignal<Option<String>> {
    let early = RwSignal::new(None::<String>);
    let timer = StoredValue::new(None::<TimeoutHandle>);
    let stop = move || {
        if let Some(timer) = timer.try_update_value(Option::take).flatten() {
            timer.clear();
        }
    };
    on_cleanup(stop);
    Effect::new(move |_| {
        stop();
        let wait = wait.get();
        early.set((wait > 0).then(|| {
            let when = js_sys::Date::new(&(js_sys::Date::now() + f64::from(wait) * 1000.0).into());
            // The minute that is not over yet does not count.
            let minutes = when.get_hours() * 60 + when.get_minutes() + 1;
            format!("{}:{:02}", minutes / 60 % 24, minutes % 60)
        }));
        if wait > 0 {
            let over = move || early.set(None);
            timer.set_value(set_timeout_with_handle(over, Duration::from_secs(wait.into())).ok());
        }
    });
    early
}
