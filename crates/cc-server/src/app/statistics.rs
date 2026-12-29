//! The numbers of the videos that are out. They are read every few hours and when somebody looks at the
//! page; what was read last stays in memory for the page, and a line for each day in the database.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use axum::Json;
use axum::extract::{Path, State};
use cc_core::api::{Purpose, Visibility};
use cc_core::stats::{ClipNumbers, Login, Reader, Seen, Span, Statistics, video_id};
use cc_core::{Service, api};
use cc_publish::{Grant, NoAnswer, Read, ReadVideo};
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;

use super::{Answer, App};
use crate::store::{Count, Out};

/// What is younger than this is shown as it is.
const FRESH: Duration = Duration::from_mins(10);
/// The same for all clips at once: that is a question for each of them.
const FRESH_ALL: Duration = Duration::from_hours(1);
/// After a failure nobody asks again sooner.
const PAUSE: Duration = Duration::from_mins(1);
/// So long the page waits for a reading. It goes on, and the page asks again.
const WAIT: Duration = Duration::from_secs(20);

pub const YOUTUBE: Service = Service::Youtube;

/// What was read last.
#[derive(Default)]
pub struct Board {
    /// Held by the one that reads.
    alone: tokio::sync::Mutex<()>,
    last: Mutex<Last>,
}

#[derive(Default)]
struct Last {
    /// Of which login this is, by the time it was written. Another one may see another channel.
    login: Option<SystemTime>,
    channel: Option<String>,
    /// By the id of the video.
    videos: HashMap<String, Kept>,
    /// The last reading of this video that has failed, until one is good.
    failed: HashMap<String, (Instant, NoAnswer)>,
}

#[derive(Clone)]
struct Kept {
    at: Instant,
    /// The same moment for the person, in UTC.
    read: String,
    /// Nothing when YouTube does not show it.
    video: Option<ReadVideo>,
}

impl Kept {
    fn is_young(&self, fresh: Duration) -> bool {
        let has_all = !matches!(self.video, Some(ReadVideo::Ours(_, Some(_))));
        // Somebody may be making it public just now.
        let is_hidden = self.is_seen_by_all() == Some(false);
        self.at.elapsed() < if has_all && !is_hidden { fresh } else { fresh.min(PAUSE) }
    }

    /// Nothing when YouTube has not told it.
    fn is_seen_by_all(&self) -> Option<bool> {
        match &self.video {
            Some(ReadVideo::Ours(counted, _)) => Some(counted.visibility == Visibility::Public),
            _ => None,
        }
    }

    fn last_day(&self) -> Option<Date> {
        match &self.video {
            Some(ReadVideo::Ours(counted, _)) => counted.days.last().map(|day| day.date),
            _ => None,
        }
    }
}

impl Last {
    /// Takes in what was read. Days that could not be had now stay as they were.
    fn take(&mut self, ids: &[String], read: &Read, when: &str) {
        self.channel = Some(read.channel.clone());
        for id in ids {
            self.failed.remove(id);
            let mut video = read.videos.get(id).cloned();
            if let Some(ReadVideo::Ours(new, Some(_))) = &mut video
                && let Some(Some(ReadVideo::Ours(old, _))) = self.videos.get(id).map(|k| &k.video)
            {
                new.days.clone_from(&old.days);
            }
            self.videos.insert(id.clone(), Kept { at: Instant::now(), read: when.into(), video });
        }
    }
}

/// The id of the video on YouTube.
pub fn id_of(out: &Out) -> Option<&str> {
    video_id(out.link.as_deref()?)
}

/// Our day at this moment.
fn day_here(now: Timestamp, zone: &TimeZone) -> Date {
    now.to_zoned_datetime(zone.clone()).date()
}

fn seen(kept: Option<&Kept>) -> Seen {
    match kept.map(|kept| &kept.video) {
        None => Seen::NotRead,
        Some(None) => Seen::Missing,
        Some(Some(ReadVideo::OtherChannel(name))) => Seen::OtherChannel(name.clone()),
        Some(Some(ReadVideo::Ours(counted, _))) => Seen::Counted(counted.clone()),
    }
}

impl App {
    /// Reads the numbers now and then `every` so often, whatever goes wrong on the way. Without a
    /// login for it nothing is asked.
    pub fn begin_reading(&self, every: Duration) {
        let app = self.clone();
        tokio::spawn(async move {
            loop {
                // In a task of its own, so that not even a panic ends this.
                if let Err(error) = tokio::spawn(app.clone().read_numbers(None, None)).await {
                    tracing::error!(%error, "reading the numbers");
                }
                tokio::time::sleep(every).await;
            }
        });
    }

    fn board(&self) -> MutexGuard<'_, Last> {
        let mut last = self.0.board.last.lock().unwrap_or_else(PoisonError::into_inner);
        let login = self.0.services.reading.written();
        if last.login != login {
            *last = Last { login, ..Last::default() };
        }
        last
    }

    /// What was read last about a video.
    pub(super) fn video(&self, id: &str) -> Option<ReadVideo> {
        self.board().videos.get(id)?.video.clone()
    }

    /// Whether the public sees a video that is out, as far as it was read.
    pub(super) fn is_seen_by_all(&self, service: Service, link: Option<&str>) -> Option<bool> {
        let id = video_id(link.filter(|_| service == YOUTUBE)?)?;
        self.board().videos.get(id)?.is_seen_by_all()
    }

    /// The clips that are out, or only this one.
    pub(super) fn out(&self, clip: Option<&str>) -> Result<Vec<Out>, api::Error> {
        let mut out = self.0.store.out(YOUTUBE)?;
        out.retain(|one| clip.is_none_or(|clip| one.clip == clip));
        Ok(out)
    }

    /// The videos of which nothing younger than `fresh` is known.
    fn old(&self, out: &[Out], fresh: Option<Duration>) -> Vec<String> {
        let last = self.board();
        let is_young = |id: &str| {
            let has_just_failed = last.failed.get(id).is_some_and(|(at, _)| at.elapsed() < PAUSE);
            fresh.is_some_and(|fresh| {
                has_just_failed || last.videos.get(id).is_some_and(|kept| kept.is_young(fresh))
            })
        };
        out.iter().filter_map(id_of).filter(|id| !is_young(id)).map(Into::into).collect()
    }

    /// Reads what is older than `fresh`, or everything, and writes it down.
    pub(super) async fn read_numbers(self, clip: Option<String>, fresh: Option<Duration>) {
        let _alone = self.0.board.alone.lock().await;
        let reading = &self.0.services.reading;
        // One that was refused is tried again only by the clock.
        match reading.login() {
            Login::Ready => {}
            Login::Refused(_) if fresh.is_none() => {}
            Login::None | Login::Refused(_) => return,
        }
        let Ok(out) = self.out(clip.as_deref()) else { return };
        // Whoever was here before may have read it.
        let ids = self.old(&out, fresh);
        // Without any video the name of the channel is still wanted.
        // By the clock the login itself is asked for too.
        if ids.is_empty() && fresh.is_some() && (!out.is_empty() || self.board().channel.is_some())
        {
            return;
        }
        let login = reading.written();
        let seen = |one: &Out| self.is_seen_by_all(YOUTUBE, one.link.as_deref());
        let before: Vec<_> = out.iter().map(seen).collect();
        let read = reading.read(&ids).await;
        let now = Timestamp::now();
        self.note_grant(now);
        let read = {
            let mut last = self.board();
            if last.login != login {
                // It was connected anew meanwhile, and this is of the old one.
                return;
            }
            match read {
                Err(why) => {
                    tracing::warn!(?why, "the numbers were not read");
                    let failed = ids.iter().map(|id| (id.clone(), (Instant::now(), why)));
                    last.failed.extend(failed);
                    return;
                }
                Ok(read) => {
                    last.take(&ids, &read, &now.to_string());
                    read
                }
            }
        };
        tracing::info!(videos = ids.len(), "the numbers were read");
        for (one, before) in out.iter().zip(before) {
            let now = seen(one);
            if now != before {
                tracing::info!(clip = one.clip, is_public = ?now, "who sees the video was read");
                self.tell(&one.clip);
            }
        }
        let (app, counts) = (self.clone(), counts(&out, &read, now, &self.0.zone));
        let written = tokio::task::spawn_blocking(move || app.0.store.count(&counts)).await;
        if !matches!(written, Ok(Ok(()))) {
            tracing::error!("the numbers of this day are not written");
        }
    }

    /// Whoever has taken the login away wants the numbers gone too.
    fn note_grant(&self, now: Timestamp) {
        let store = &self.0.store;
        let noted = match self.0.services.reading.take_grant() {
            None => return,
            Some(Grant::Valid) => store.login_is_valid(YOUTUBE).map(|()| 0),
            Some(Grant::Revoked) => store.login_is_revoked(YOUTUBE, now.as_second()),
        };
        match noted {
            Ok(0) => {}
            Ok(lines) => tracing::warn!(
                lines,
                "the login for the numbers has not been valid for 28 days: the counts are deleted"
            ),
            Err(_) => tracing::error!("nothing is noted about the login for the numbers"),
        }
    }

    async fn statistics(&self, clip: Option<String>, fresh: Duration) -> Answer<Statistics> {
        let out = self.out(clip.as_deref())?;
        let mut is_reading = false;
        let is_wanted = self.board().channel.is_none() || !self.old(&out, Some(fresh)).is_empty();
        if is_wanted {
            // It goes on when nobody waits for it any more.
            let reading = tokio::spawn(self.clone().read_numbers(clip, Some(fresh)));
            is_reading = tokio::time::timeout(WAIT, reading).await.is_err();
        }
        let clips = self.reading(move |app| Ok(app.numbers(out))).await?;
        // Without a login nobody asks Google, so nothing is deleted either.
        let is_refused = matches!(self.0.services.reading.login(), Login::Refused(_));
        let deletion = self.0.store.deletion(YOUTUBE)?.filter(|_| is_refused);
        let deletion = deletion
            .and_then(|at| Timestamp::from_second(at).ok())
            .map(|at| day_here(at, &self.0.zone));
        let reading = &self.0.services.reading;
        let last = self.board();
        Ok(Json(Statistics {
            reader: Reader {
                login: reading.login(),
                can_connect: self.0.address.is_some() && reading.can_connect(),
                channel: last.channel.clone(),
            },
            is_reading,
            deletion,
            last: last.videos.values().filter_map(Kept::last_day).max(),
            clips,
        }))
    }

    fn numbers(&self, out: Vec<Out>) -> Vec<ClipNumbers> {
        // Before the lock: it reads files.
        let titled = out.into_iter().map(|out| {
            let found = self.0.clips.find(&out.clip);
            (found.is_some(), found.and_then(|found| found.file).map(|file| file.title), out)
        });
        let titled: Vec<_> = titled.collect();
        let last = self.board();
        let all = titled.into_iter().map(|(is_there, title, out)| {
            let kept = id_of(&out).and_then(|id| last.videos.get(id));
            let of_days = match kept.map(|kept| &kept.video) {
                Some(Some(ReadVideo::Ours(_, why))) => *why,
                _ => None,
            };
            let has_link = id_of(&out).is_some();
            // What is wrong with the login is told once, beside its key.
            let failed = id_of(&out).and_then(|id| last.failed.get(id));
            let why = failed.map(|(_, why)| *why).or(of_days);
            ClipNumbers {
                title: title.unwrap_or(if out.title.is_empty() {
                    out.clip.clone()
                } else {
                    out.title
                }),
                slug: out.clip,
                link: out.link,
                is_there,
                read: kept.map(|kept| kept.read.clone()),
                seen: if has_link { seen(kept) } else { Seen::NoLink },
                trouble: why.map(|why| why.words(Purpose::Read)),
            }
        });
        all.collect()
    }
}

/// The lines for the database. Only of videos with numbers of their own.
fn counts(out: &[Out], read: &Read, now: Timestamp, zone: &TimeZone) -> Vec<Count> {
    let day = day_here(now, zone).to_string();
    let one = |out: &Out| {
        let video = id_of(out)?;
        let ReadVideo::Ours(counted, why) = read.videos.get(video)? else { return None };
        let until = counted.days.last().map(|day| day.date);
        Some(Count {
            clip: out.clip.clone(),
            service: YOUTUBE,
            day: day.clone(),
            video: video.into(),
            read: now.to_string(),
            numbers: Span::All.numbers(counted, until),
            until: until.filter(|_| why.is_none()).map(|day| day.to_string()),
        })
    };
    out.iter().filter_map(one).collect()
}

pub async fn of_all(State(app): State<App>) -> Answer<Statistics> {
    app.statistics(None, FRESH_ALL).await
}

pub async fn of_clip(State(app): State<App>, Path(slug): Path<String>) -> Answer<Statistics> {
    app.statistics(Some(slug), FRESH).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use cc_core::stats::{Counted, Numbers};

    #[test]
    fn a_video_that_is_hidden_is_soon_read_again() {
        let kept = |visibility| {
            let since = "2026-12-01".parse().unwrap();
            let counted = Counted { now: Numbers::default(), days: Vec::new(), since, visibility };
            let at = Instant::now().checked_sub(PAUSE * 2).unwrap();
            Kept { at, read: String::new(), video: Some(ReadVideo::Ours(counted, None)) }
        };
        assert!(kept(Visibility::Public).is_young(FRESH));
        assert!(!kept(Visibility::Private).is_young(FRESH));
        assert!(!kept(Visibility::Unlisted).is_young(FRESH_ALL));
    }

    #[test]
    fn a_day_here_begins_at_our_midnight() {
        let zone = TimeZone::get("Europe/Bratislava").unwrap();
        let day = |at: &str| day_here(at.parse().unwrap(), &zone).to_string();
        assert_eq!(day("2026-12-28T22:59:00Z"), "2026-12-28");
        assert_eq!(day("2026-12-28T23:00:00Z"), "2026-12-29");
        // In summer it is an hour more.
        assert_eq!(day("2026-07-01T22:00:00Z"), "2026-07-02");
    }
}
