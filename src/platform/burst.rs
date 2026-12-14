//! Folder events gathered into bursts, so a listing refreshes once for a copy of many files.

use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long a burst gathers after its first event (docs/linux-integration.md, section 7: about 100 ms).
pub const GATHER: Duration = Duration::from_millis(100);
// Under steady changes each burst gathers twice as long as the last, up to this: a large folder's listing ends
// between two bursts instead of being restarted by every one.
const MAX_GATHER: Duration = Duration::from_secs(2);
const STEADY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Burst {
    folders: Vec<PathBuf>,
    since: Option<Instant>,
    gather: Duration,
    taken: Option<Instant>,
}

impl Burst {
    pub fn add(&mut self, folder: PathBuf, now: Instant) {
        if !self.folders.contains(&folder) {
            self.folders.push(folder);
        }
        if self.since.is_none() {
            let steady = self
                .taken
                .is_some_and(|taken| now.saturating_duration_since(taken) < STEADY);
            self.gather = match steady {
                true => (self.gather * 2).min(MAX_GATHER),
                false => GATHER,
            };
            self.since = Some(now);
        }
    }

    /// How long until the burst is due; None while nothing changed.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        self.since.map(|since| {
            self.gather
                .saturating_sub(now.saturating_duration_since(since))
        })
    }

    /// The burst's folders, each once, when it is due.
    pub fn take_due(&mut self, now: Instant) -> Option<Vec<PathBuf>> {
        (self.wait(now)? == Duration::ZERO).then(|| {
            self.since = None;
            self.taken = Some(now);
            std::mem::take(&mut self.folders)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_gathers_each_folder_once_from_its_first_event() {
        let start = Instant::now();
        let mut burst = Burst::default();
        assert_eq!(burst.wait(start), None);
        burst.add("/a".into(), start);
        burst.add("/b".into(), start + Duration::from_millis(60));
        burst.add("/a".into(), start + Duration::from_millis(90));
        assert_eq!(
            burst.wait(start + Duration::from_millis(60)),
            Some(Duration::from_millis(40))
        );
        assert_eq!(burst.take_due(start + Duration::from_millis(99)), None);
        let due = burst.take_due(start + GATHER).unwrap();
        assert_eq!(due, [PathBuf::from("/a"), PathBuf::from("/b")]);
        assert_eq!(burst.wait(start + GATHER), None);
        burst.add("/c".into(), start + Duration::from_secs(5));
        assert_eq!(burst.wait(start + Duration::from_secs(5)), Some(GATHER));
    }

    #[test]
    fn steady_changes_gather_longer_up_to_a_limit_and_a_pause_resets_it() {
        let mut now = Instant::now();
        let mut burst = Burst::default();
        let mut waits = Vec::new();
        for _ in 0..7 {
            burst.add("/a".into(), now);
            let wait = burst.wait(now).unwrap();
            waits.push(wait.as_millis());
            now += wait;
            assert!(burst.take_due(now).is_some());
        }
        assert_eq!(waits, [100, 200, 400, 800, 1600, 2000, 2000]);
        now += STEADY;
        burst.add("/a".into(), now);
        assert_eq!(burst.wait(now), Some(GATHER));
    }
}
