//! The app's listing pool: four threads shared by every window, the folder on screen served first.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, LazyLock, Mutex};

use crate::platform::lock;

/// What a job is for: the folder on screen goes before the rest (the other pane, a column's count).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Background,
    Visible,
}

const THREADS: usize = 4;
/// A folder past this many entries is filled by every thread at once; a smaller one by one.
pub const SPLIT_PAST: usize = 5_000;

struct Job {
    priority: Priority,
    order: u64,
    run: Box<dyn FnOnce() + Send>,
}

// The heap pops the highest priority, then the job asked first.
impl Ord for Job {
    fn cmp(&self, other: &Self) -> Ordering {
        self.priority
            .cmp(&other.priority)
            .then(other.order.cmp(&self.order))
    }
}

impl PartialOrd for Job {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Job {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Job {}

struct Queue {
    jobs: Mutex<(BinaryHeap<Job>, u64)>,
    ready: Condvar,
}

static QUEUE: LazyLock<Arc<Queue>> = LazyLock::new(|| {
    let queue = Arc::new(Queue {
        jobs: Mutex::new((BinaryHeap::new(), 0)),
        ready: Condvar::new(),
    });
    for _ in 0..THREADS {
        let queue = queue.clone();
        std::thread::spawn(move || {
            loop {
                let mut jobs = lock(&queue.jobs);
                while jobs.0.is_empty() {
                    jobs = queue
                        .ready
                        .wait(jobs)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
                let job = jobs.0.pop();
                drop(jobs);
                // A job that panics loses its answer, not the thread.
                if let Some(job) = job {
                    let _ = catch_unwind(AssertUnwindSafe(job.run));
                }
            }
        });
    }
    queue
});

pub fn run(priority: Priority, job: impl FnOnce() + Send + 'static) {
    let mut jobs = lock(&QUEUE.jobs);
    jobs.1 += 1;
    let order = jobs.1;
    jobs.0.push(Job {
        priority,
        order,
        run: Box::new(job),
    });
    QUEUE.ready.notify_one();
}

/// Maps `items` with `each` on the pool, in one chunk per thread past `SPLIT_PAST` items, and hands `done` the
/// results in the items' order, without the ones `each` drops. Nothing reaches `done` once `wanted` answers false.
pub fn map<A, B>(
    items: Vec<A>,
    priority: Priority,
    wanted: Arc<dyn Fn() -> bool + Send + Sync>,
    each: impl Fn(A) -> Option<B> + Send + Sync + 'static,
    done: impl FnOnce(Vec<B>) + Send + 'static,
) where
    A: Send + 'static,
    B: Send + 'static,
{
    let chunks = chunked(items, THREADS);
    let count = chunks.len();
    let results = Arc::new(Mutex::new((
        Vec::from_iter((0..count).map(|_| None)),
        count,
    )));
    let (each, done) = (Arc::new(each), Arc::new(Mutex::new(Some(done))));
    for (at, chunk) in chunks.into_iter().enumerate() {
        let (results, each, done, wanted) =
            (results.clone(), each.clone(), done.clone(), wanted.clone());
        run(priority, move || {
            if !wanted() {
                return;
            }
            let mapped: Vec<B> = chunk.into_iter().filter_map(|item| each(item)).collect();
            let mut results = lock(&results);
            results.0[at] = Some(mapped);
            results.1 -= 1;
            if results.1 > 0 || !wanted() {
                return;
            }
            let all = results
                .0
                .iter_mut()
                .flat_map(|chunk| chunk.take().unwrap_or_default())
                .collect();
            drop(results);
            if let Some(done) = lock(&done).take() {
                done(all);
            }
        });
    }
}

// One chunk for a small list, else `parts` chunks in order.
fn chunked<A>(mut items: Vec<A>, parts: usize) -> Vec<Vec<A>> {
    if items.len() <= SPLIT_PAST {
        return vec![items];
    }
    let size = items.len().div_ceil(parts);
    let mut chunks = Vec::new();
    while !items.is_empty() {
        let rest = items.split_off(size.min(items.len()));
        chunks.push(std::mem::replace(&mut items, rest));
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn the_visible_folder_goes_first_then_the_job_asked_first() {
        let job = |priority, order| Job {
            priority,
            order,
            run: Box::new(|| {}),
        };
        let mut heap = BinaryHeap::from([
            job(Priority::Background, 1),
            job(Priority::Visible, 3),
            job(Priority::Visible, 2),
        ]);
        let popped: Vec<_> =
            std::iter::from_fn(|| heap.pop().map(|job| (job.priority, job.order))).collect();
        assert_eq!(
            popped,
            [
                (Priority::Visible, 2),
                (Priority::Visible, 3),
                (Priority::Background, 1)
            ]
        );
    }

    #[test]
    fn a_large_list_maps_in_chunks_and_keeps_its_order() {
        assert_eq!(chunked((0..10).collect(), 4).len(), 1);
        let big: Vec<usize> = (0..SPLIT_PAST * 2 + 1).collect();
        assert_eq!(chunked(big.clone(), 4).len(), 4);
        let (sender, mapped) = mpsc::channel();
        let odd = |n: usize| (n % 2 == 1).then_some(n);
        map(
            big.clone(),
            Priority::Visible,
            Arc::new(|| true),
            odd,
            move |all| {
                let _ = sender.send(all);
            },
        );
        let all = mapped.recv().unwrap();
        assert_eq!(all, big.into_iter().filter_map(odd).collect::<Vec<_>>());
    }

    #[test]
    fn an_unwanted_map_answers_nothing() {
        let (sender, mapped) = mpsc::channel::<Vec<usize>>();
        map(
            vec![1, 2],
            Priority::Visible,
            Arc::new(|| false),
            Some,
            move |all| {
                let _ = sender.send(all);
            },
        );
        assert!(
            mapped
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err()
        );
    }
}
