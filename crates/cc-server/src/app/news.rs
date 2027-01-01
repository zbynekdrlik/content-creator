//! Notifications to the phones of those who want them: what is new at the clips, and the devices.
//! Nothing here publishes, and nothing waits for it.

use std::collections::{BTreeSet, HashMap};
use std::sync::{MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::header;
use axum::response::IntoResponse;
use axum::{Extension, Json};
use cc_core::api;
use cc_core::news::News;
use tokio::task::JoinSet;
use wstack_push::{Device, Note, Push, Sent, WORKER};

use super::{Answer, App, Who};

/// How often the folder with the clips is looked at: what the session puts there says nothing.
const LOOK: Duration = Duration::from_secs(30);
/// Later than this nobody needs it any more, in seconds.
const OLD: i64 = 24 * 60 * 60;
/// When the service of a phone cannot, it is tried again, after longer and longer, until it is old.
const AGAIN: Duration = Duration::from_mins(1);
/// Longer than this no service makes us wait.
const LONGEST: Duration = Duration::from_hours(1);

/// What the watcher goes by.
pub struct Pace {
    /// Between two looks when nothing has changed.
    pub look: Duration,
    /// A video that has changed has to be the same again after this time: it may still be written.
    pub settle: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self { look: LOOK, settle: Duration::from_secs(3) }
    }
}

impl Pace {
    /// Nobody waits for half a minute there.
    #[must_use]
    pub const fn of_tests() -> Self {
        Self { look: Duration::from_millis(200), settle: Duration::from_millis(50) }
    }
}

/// The fingerprints of all clips.
type Videos = HashMap<String, Option<String>>;

#[derive(Clone)]
struct Looks {
    last: Videos,
    /// As the open pages were told.
    shown: Videos,
}

impl App {
    /// From now on every device hears what is new. Without [`Self::with_push`] it does nothing.
    pub fn begin_news(&self, pace: Pace) {
        if self.0.push.is_none() {
            return;
        }
        let app = self.clone();
        tokio::spawn(async move {
            let mut changed = app.0.changed.subscribe();
            let mut looks: Option<Looks> = None;
            loop {
                // In a task of its own, so that not even a panic ends this.
                let before = looks.clone();
                let round = tokio::spawn(app.clone().tell_news(before)).await;
                let is_settled = match round {
                    Ok(Ok(now)) => {
                        let is_settled = looks.as_ref().is_some_and(|looks| looks.last == now.last);
                        looks = Some(now);
                        is_settled
                    }
                    Ok(Err(error)) => {
                        tracing::error!(?error, "what is new is not known");
                        true
                    }
                    Err(error) => {
                        tracing::error!(%error, "what is new");
                        true
                    }
                };
                if is_settled {
                    // Whoever has missed some changes just looks again.
                    let _ = tokio::time::timeout(pace.look, changed.recv()).await;
                }
                // More changes often come together, and then one look is enough.
                tokio::time::sleep(pace.settle).await;
                changed = changed.resubscribe();
            }
        });
    }

    /// Looks at all clips, writes down what is new and sends it.
    async fn tell_news(self, before: Option<Looks>) -> Result<Looks, api::Error> {
        let looked = self.reading(move |app| {
            let clips = app.all_clips()?;
            let now: Videos =
                clips.iter().map(|clip| (clip.slug.clone(), clip.fingerprint.clone())).collect();
            let mut shown = now.clone();
            // At the first look nobody knows yet which videos are whole.
            if let Some(Looks { last, shown: before }) = before {
                shown = before;
                let is_same = |clip: &api::Clip| last.get(&clip.slug) == Some(&clip.fingerprint);
                let clips: Vec<_> = clips.into_iter().filter(is_same).collect();
                app.0.store.look_for_news(&clips)?;
                // The open pages show it too. Nobody else tells them of a folder.
                for clip in &clips {
                    if shown.get(&clip.slug) != Some(&clip.fingerprint) {
                        shown.insert(clip.slug.clone(), clip.fingerprint.clone());
                        app.tell(&clip.slug);
                    }
                }
            }
            Ok((Looks { last: now, shown }, app.0.store.waiting_news()?))
        });
        let (now, waiting) = looked.await?;
        for (id, at, news) in waiting {
            // One that could not be taken away the last time is not sent again.
            let is_sent = self.sent().contains(&id);
            if !is_sent && crate::store::now() - at < OLD {
                self.send_to_all(&news).await?;
                self.sent().insert(id);
            }
            match self.0.store.end_news(id) {
                Ok(()) => drop(self.sent().remove(&id)),
                // The others do not wait for it, and the next look tries it again.
                Err(error) => tracing::error!(?error, id, "a notification that was sent stays"),
            }
        }
        Ok(now)
    }

    fn sent(&self) -> MutexGuard<'_, BTreeSet<i64>> {
        self.0.sent.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn send_to_all(&self, news: &News) -> Result<(), api::Error> {
        let devices = self.0.store.devices()?;
        tracing::info!(clip = news.slug, what = news.title, devices = devices.len(), "news");
        let mut all = JoinSet::new();
        for device in devices {
            all.spawn(self.clone().send_to(device, note(news)));
        }
        while let Some(one) = all.join_next().await {
            if let Err(error) = one {
                tracing::error!(%error, "a notification");
            }
        }
        Ok(())
    }

    /// Ends after the first try. When it has to be tried again, that goes on without the others.
    async fn send_to(self, device: Device, note: Note) {
        let Some(wait) = self.try_to(&device, &note).await else { return };
        tokio::spawn(async move {
            let (begun, mut wait, mut pause) = (Instant::now(), wait, AGAIN);
            while (begun.elapsed() + wait).as_secs() < OLD.unsigned_abs() {
                tokio::time::sleep(wait).await;
                // It may have been turned off meanwhile.
                if !self.0.store.devices().is_ok_and(|all| all.contains(&device)) {
                    return;
                }
                match self.try_to(&device, &note).await {
                    Some(wanted) => {
                        pause = (pause * 2).min(LONGEST);
                        wait = wanted.max(pause);
                    }
                    None => return,
                }
            }
            tracing::warn!(what = note.title, "a device did not get a notification");
        });
    }

    /// How long to wait before another try, when there is to be one.
    async fn try_to(&self, device: &Device, note: &Note) -> Option<Duration> {
        let push = self.0.push.as_ref().filter(|_| self.may_reach(device))?;
        match push.send(device, note).await {
            Sent::Later(wait) => return Some(wait.unwrap_or(AGAIN).clamp(AGAIN, LONGEST)),
            Sent::Gone => {
                if let Err(error) = self.0.store.remove_device(&device.endpoint) {
                    tracing::error!(?error, "a device that is gone stays");
                }
            }
            // The part has written down why.
            Sent::Sent | Sent::Refused(_) => {}
        }
        None
    }

    /// In a test only the stand-in.
    fn may_reach(&self, device: &Device) -> bool {
        let only = self.0.only_phones_at.as_ref();
        only.is_none_or(|only| device.endpoint.starts_with(&format!("{only}/")))
    }

    fn push(&self) -> Result<&Push, api::Error> {
        self.0.push.as_ref().ok_or(api::Error::NotFound)
    }
}

fn note(news: &News) -> Note {
    Note {
        open: Some(format!("/#/{}", news.slug)),
        // The same again takes the place of the one before, and two different ones stand together.
        tag: Some(format!("{} {} {}", news.slug, news.title, news.body)),
        ..Note::new(&news.title, &news.body)
    }
}

/// What a browser needs to turn itself on.
pub async fn key(State(app): State<App>) -> Answer<api::NotifyKey> {
    Ok(Json(api::NotifyKey { key: app.push()?.public() }))
}

pub async fn turn_on(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Json(device): Json<Device>,
) -> Answer<()> {
    let known = app.push()?.knows(&device);
    if known.is_err() || !app.may_reach(&device) {
        tracing::warn!(who, ?known, "this is no device");
        let words = "Tento prehliadač posiela upozornenia cez službu, ktorú nepoznáme.";
        return Err(api::Error::Text(words.into()).into());
    }
    app.0.store.add_device(&who, &device)?;
    Ok(Json(()))
}

pub async fn turn_off(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Json(api::NotifyOff { endpoint }): Json<api::NotifyOff>,
) -> Answer<()> {
    if app.0.store.remove_device(&endpoint)? {
        tracing::info!(who, "a device gets no notifications any more");
    }
    Ok(Json(()))
}

/// What the page's own `sw.js` takes in.
pub async fn worker() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/javascript")], WORKER)
}
