use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::watch;

use crate::store::Attempt;

/// So long it counts that the service does not know. It may take longer to answer than anybody waits,
/// and the person who comes back must find the answer.
const DOES_NOT_KNOW: Duration = Duration::from_mins(10);
/// So long everything else counts that a question has ended with.
const FRESH: Duration = Duration::from_secs(60);
/// So long an attempt that nobody asks about any more is remembered.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// How far the question is whether the video of an attempt is out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Asking,
    /// The service has said it for sure, and it is not written down yet.
    Writing,
    /// It is written down.
    Settled,
    /// The service has answered, and does not know.
    Open,
    /// It says that it still works on the video. That never counts for the next question.
    Working,
    /// It has not answered for as long as we wait.
    Silent,
    /// It has said it for sure, but somebody had decided meanwhile, so nothing was written down.
    TooLate,
}

#[derive(Clone, Copy, Debug)]
pub struct Ask {
    pub stage: Stage,
    /// When this stage began.
    at: Instant,
    /// The first question without an answer. The time in which the service was busy with another clip
    /// does not count: it was not asked then.
    pub since: Option<Instant>,
}

impl Ask {
    pub fn is_over(&self) -> bool {
        !matches!(self.stage, Stage::Asking | Stage::Writing)
    }

    /// Whether the service has answered a short time ago that it does not know.
    pub fn does_not_know(&self) -> bool {
        self.stage == Stage::Open && self.at.elapsed() < DOES_NOT_KNOW
    }

    /// Whether what the question has ended with still counts.
    fn counts(&self) -> bool {
        match self.stage {
            Stage::Open => self.does_not_know(),
            // The decision may have been taken back.
            Stage::TooLate | Stage::Working => false,
            _ => self.at.elapsed() < FRESH,
        }
    }

    /// Whether the service has been silent for `long`, also while the last question still hangs.
    pub fn is_silent(&self, long: Duration) -> bool {
        matches!(self.stage, Stage::Asking | Stage::Silent)
            && self.since.is_some_and(|since| since.elapsed() >= long)
    }
}

/// The questions that go on while nobody waits for them, one for each attempt.
#[derive(Default)]
pub struct Asks(Mutex<HashMap<Attempt, watch::Receiver<Ask>>>);

impl Asks {
    fn all(&self) -> MutexGuard<'_, HashMap<Attempt, watch::Receiver<Ask>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn about(&self, attempt: &Attempt) -> Option<Ask> {
        self.all().get(attempt).map(|ask| *ask.borrow())
    }

    /// The question that is under way or was just answered; otherwise `begin` gets a new one.
    pub fn ask(&self, attempt: &Attempt, begin: impl FnOnce(Asking)) -> watch::Receiver<Ask> {
        let mut all = self.all();
        all.retain(|_, ask| {
            let ask = *ask.borrow();
            !ask.is_over() || ask.at.elapsed() < KEPT
        });
        let last = all.get(attempt).map(|ask| (ask.clone(), *ask.borrow()));
        // One whose task has died is no question any more.
        if let Some((ask, now)) = &last
            && if now.is_over() { now.counts() } else { ask.has_changed().is_ok() }
        {
            return ask.clone();
        }
        // Who was silent before does not get all the time once more.
        let since = last.and_then(|(_, now)| {
            now.since
                .filter(|_| !matches!(now.stage, Stage::Open | Stage::Working | Stage::TooLate))
        });
        let (tell, ask) = watch::channel(Ask { stage: Stage::Asking, at: Instant::now(), since });
        begin(Asking(tell));
        all.insert(attempt.clone(), ask.clone());
        ask
    }
}

/// For the task that asks.
pub struct Asking(watch::Sender<Ask>);

impl Asking {
    pub fn now(&self) -> Ask {
        *self.0.borrow()
    }

    pub fn stage(&self, stage: Stage) {
        self.0.send_modify(|ask| (ask.stage, ask.at) = (stage, Instant::now()));
    }

    /// The service was busy with another clip for so long. It was not silent then.
    pub fn was_busy(&self, long: Duration) {
        self.0.send_modify(|ask| ask.since = ask.since.map(|since| since + long));
    }

    pub fn since(&self, since: Option<Instant>) {
        self.0.send_modify(|ask| ask.since = since);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt(number: i64) -> Attempt {
        Attempt { clip: "klip".into(), service: cc_core::Service::Youtube, number }
    }

    #[test]
    fn a_question_is_asked_once() {
        let asks = Asks::default();
        let mut first = None;
        asks.ask(&attempt(1), |asking| first = Some(asking));
        let first = first.unwrap();
        asks.ask(&attempt(1), |_| panic!("it is under way"));
        first.stage(Stage::Open);
        assert!(asks.ask(&attempt(1), |_| panic!("it was just answered")).borrow().is_over());
        let mut is_new = false;
        asks.ask(&attempt(2), |_| is_new = true);
        assert!(is_new, "another attempt is another question");
        // Its task is gone without a word.
        let mut is_new = false;
        asks.ask(&attempt(2), |_| is_new = true);
        assert!(is_new);
    }

    #[test]
    fn silence_is_counted_from_the_first_question_and_only_without_an_answer() {
        let asks = Asks::default();
        let mut asking = None;
        asks.ask(&attempt(1), |new| asking = Some(new));
        let asking = asking.unwrap();
        let is_silent = |long| asks.about(&attempt(1)).unwrap().is_silent(long);
        assert!(!is_silent(Duration::ZERO), "nobody was asked yet");
        asking.since(Some(Instant::now()));
        assert!(is_silent(Duration::ZERO) && !is_silent(Duration::from_secs(60)));
        for stage in [Stage::Writing, Stage::Settled, Stage::Open] {
            asking.stage(stage);
            assert!(!is_silent(Duration::ZERO), "{stage:?}");
        }
        asking.stage(Stage::Silent);
        assert!(is_silent(Duration::ZERO));
    }

    #[test]
    fn that_the_service_does_not_know_counts_for_ten_minutes() {
        let ago = |minutes| Instant::now().checked_sub(Duration::from_mins(minutes)).unwrap();
        for (stage, minutes, is_asked_anew) in [
            (Stage::Open, 9, false),
            (Stage::Open, 11, true),
            // Silence is no answer, and may end at any time.
            (Stage::Silent, 2, true),
        ] {
            let asks = Asks::default();
            let mut asking = None;
            asks.ask(&attempt(1), |new| asking = Some(new));
            let asking = asking.unwrap();
            asking.0.send_modify(|ask| (ask.stage, ask.at) = (stage, ago(minutes)));
            let mut is_new = false;
            asks.ask(&attempt(1), |_| is_new = true);
            assert_eq!(is_new, is_asked_anew, "{stage:?} {minutes}");
        }
    }

    #[test]
    fn time_in_which_the_service_was_busy_is_no_silence() {
        let asks = Asks::default();
        let mut asking = None;
        asks.ask(&attempt(1), |new| asking = Some(new));
        let asking = asking.unwrap();
        asking.was_busy(Duration::from_mins(9));
        assert_eq!(asking.now().since, None, "nobody was asked yet");
        asking.since(Instant::now().checked_sub(Duration::from_mins(11)));
        assert!(asking.now().is_silent(Duration::from_mins(10)));
        asking.was_busy(Duration::from_mins(9));
        assert!(!asking.now().is_silent(Duration::from_mins(10)));
        assert!(asking.now().is_silent(Duration::from_mins(2)));
    }
}
