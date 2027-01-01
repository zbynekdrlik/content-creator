//! What came of a press when the service took longer than we have waited. The services are asked again
//! by the server itself; this only reads.

use std::collections::{HashMap, HashSet};
use std::sync::{MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use cc_core::Service;
use cc_publish::{Done, Said};

use super::{App, Late};
use crate::store::{Attempt, Row, now};

/// After this time nobody asks any more, and a person decides also against the service.
const A_DAY: Duration = Duration::from_hours(24);
/// The longest pause between two questions about the same video.
const LONGEST: Duration = Duration::from_mins(15);
/// So often it is asked soon for the address of a video that is out, and then it is out without one.
const LOOKS_FOR_LINK: u32 = 3;

struct Asked {
    at: Instant,
    /// How often it was out without an address.
    linkless: u32,
    /// It is out, and that is not written down yet.
    out: Option<Done>,
}

/// How long the result has been unknown.
fn age(row: &Row) -> Duration {
    let since = row.since.map_or(0, |since| now().saturating_sub(since));
    Duration::from_secs(u64::try_from(since).unwrap_or(0))
}

/// The older it is, the less is new.
fn pause(age: Duration, least: Duration) -> Duration {
    (age / 10).clamp(least, LONGEST.max(least))
}

/// Whether the address of a video that is out is worth another question. Not when somebody has
/// decided meanwhile: that it is out is then to be written down at once.
const fn waits_for_address(done: &Done, linkless: u32, is_unknown: bool) -> bool {
    is_unknown && done.link.is_none() && done.note.is_none() && linkless < LOOKS_FOR_LINK
}

impl App {
    /// From now on the services are asked again for every result that is not known. `least` is the
    /// shortest pause.
    pub fn begin_asking(&self, least: Duration) {
        let app = self.clone();
        tokio::spawn(async move {
            let mut asked = HashMap::new();
            loop {
                tokio::time::sleep(least).await;
                let round = app.clone().ask_again(asked, least);
                // In a task of its own, so that not even a panic ends this.
                asked = tokio::spawn(round).await.unwrap_or_else(|error| {
                    tracing::error!(%error, "asking again");
                    HashMap::new()
                });
            }
        });
    }

    async fn ask_again(
        self,
        mut asked: HashMap<Attempt, Asked>,
        least: Duration,
    ) -> HashMap<Attempt, Asked> {
        let unknown = match self.0.store.unknown() {
            Ok(unknown) => unknown,
            Err(error) => {
                tracing::error!(?error, "which results are not known cannot be read");
                return asked;
            }
        };
        // Somebody has said "not there" of one that is out, while its address was waited for. That it
        // is out counts more, or it would go out twice.
        for (attempt, last) in &mut asked {
            if !unknown.contains(attempt)
                && let Some(done) = last.out.take()
            {
                self.record(attempt, Late::Look, Ok(done)).await;
            }
        }
        asked.retain(|attempt, _| unknown.contains(attempt));
        self.held().retain(|attempt| unknown.contains(attempt));
        for attempt in unknown {
            // It may have been decided while the ones before it were asked for.
            let (Ok(row), Some(place)) = (self.0.store.attempt(&attempt), self.place(&attempt))
            else {
                continue;
            };
            // Instagram wants to be asked about a video only for some minutes.
            let least = if attempt.service == Service::Instagram { LONGEST } else { least };
            let linkless = match asked.get(&attempt) {
                _ if age(&row) >= A_DAY => continue,
                Some(last) if last.linkless == 0 && last.at.elapsed() < pause(age(&row), least) => {
                    continue;
                }
                last => last.map_or(0, |last| last.linkless),
            };
            // Nothing when the service is busy with another clip. Then it is the next round's.
            let Some(said) = self.0.services.look_now(attempt.service, &place).await else {
                continue;
            };
            self.heard(&attempt, &said);
            let mut last = Asked { at: Instant::now(), linkless: 0, out: None };
            match said {
                Said::Sure(Ok(done))
                    if waits_for_address(&done, linkless, self.place(&attempt).is_some()) =>
                {
                    (last.linkless, last.out) = (linkless + 1, Some(done));
                }
                Said::Sure(result) => {
                    self.record(&attempt, Late::Look, result).await;
                }
                Said::Working | Said::Open | Said::Silent => {}
            }
            asked.insert(attempt, last);
        }
        asked
    }

    fn held(&self) -> MutexGuard<'_, HashSet<Attempt>> {
        self.0.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps what the service has said last about a video. One that it works on, or that is out and
    /// has no address yet, is held: nobody can say that it is not there. No answer changes nothing.
    pub(super) fn heard(&self, attempt: &Attempt, said: &Said) {
        let is_held = match said {
            Said::Working | Said::Sure(Ok(_)) => true,
            Said::Open | Said::Sure(Err(_)) => false,
            Said::Silent => return,
        };
        let is_new =
            if is_held { self.held().insert(attempt.clone()) } else { self.held().remove(attempt) };
        if is_new {
            tracing::info!(?attempt, is_held, "what the service says of a late video");
            self.tell(&attempt.clip);
        }
    }

    /// As long as this is so, nobody can say that the video is not there: it would go out twice.
    pub(super) fn is_working(&self, attempt: &Attempt, row: &Row) -> bool {
        age(row) < A_DAY && self.held().contains(attempt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_waited_for_only_while_nobody_has_decided() {
        let done = Done { link: None, note: None, answer: String::new() };
        assert!(waits_for_address(&done, 0, true));
        assert!(!waits_for_address(&done, 0, false));
        assert!(!waits_for_address(&done, LOOKS_FOR_LINK, true));
        let with = Done { link: Some("https://a".into()), ..done };
        assert!(!waits_for_address(&with, 0, true));
    }

    #[test]
    fn the_pauses_grow_and_have_an_end() {
        let minutes = Duration::from_mins;
        let least = minutes(1);
        for (old, long) in [(0, 1), (10, 1), (60, 6), (150, 15), (1000, 15)] {
            assert_eq!(pause(minutes(old), least), minutes(long), "{old}");
        }
    }
}
