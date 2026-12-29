use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};

/// Longer than this nobody sleeps before a plan: the clock on the wall may be set, or the computer
/// may have slept, and a timer notices neither.
const WAKE: Duration = Duration::from_secs(30);

/// The clock on the wall, by which plans go out. A test gives its own.
#[derive(Clone)]
pub struct Clock {
    now: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    pub(crate) wake: Duration,
}

impl Default for Clock {
    fn default() -> Self {
        Self::new(Timestamp::now, WAKE)
    }
}

impl Clock {
    /// `wake` is the longest time between two looks at it.
    pub fn new(now: impl Fn() -> Timestamp + Send + Sync + 'static, wake: Duration) -> Self {
        Self { now: Arc::new(now), wake }
    }

    /// As many seconds ahead as `file` says at the moment. Without the file it is the usual one.
    #[must_use]
    pub fn ahead_by(file: PathBuf) -> Self {
        let now = move || {
            let ahead = std::fs::read_to_string(&file).ok().and_then(|n| n.trim().parse().ok());
            Timestamp::now() + SignedDuration::from_secs(ahead.unwrap_or(0))
        };
        Self::new(now, Duration::from_millis(100))
    }

    pub(crate) fn now(&self) -> Timestamp {
        (self.now)()
    }
}
