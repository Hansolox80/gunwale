//! Work of which only the newest request matters, done away from the window: one thread does it,
//! the request that waits is replaced by a newer one, and the thread ends when nothing waits.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

pub type Job = Box<dyn FnOnce() + Send>;

pub struct Latest(Mutex<Queue>);

struct Queue {
    next: Option<Job>,
    worker: Option<JoinHandle<()>>,
    busy: bool,
}

impl Latest {
    pub const fn new() -> Self {
        Self(Mutex::new(Queue { next: None, worker: None, busy: false }))
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Never waits for the work before it.
    pub fn give(&'static self, job: Job) {
        let mut queue = self.queue();
        queue.next = Some(job);
        if queue.busy {
            return;
        }
        queue.busy = true;
        queue.worker = Some(std::thread::spawn(move || {
            loop {
                let job = {
                    let mut queue = self.queue();
                    queue.busy = queue.next.is_some();
                    queue.next.take()
                };
                match job {
                    Some(job) => job(),
                    None => break,
                }
            }
        }));
    }

    /// Before the program ends: wait for what is being done and what waits.
    pub fn finish(&self) {
        let worker = self.queue().worker.take();
        if let Some(worker) = worker {
            let _ = worker.join();
        }
    }
}

impl Default for Latest {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    #[test]
    fn a_newer_request_takes_the_place_of_the_one_that_waits_and_nobody_waits_for_the_work() {
        static WORK: Latest = Latest::new();
        static DONE: Mutex<Vec<u32>> = Mutex::new(Vec::new());
        let (release, held) = mpsc::channel::<()>();
        let (started, begun) = mpsc::channel::<()>();
        let job = |n: u32| -> Job { Box::new(move || DONE.lock().unwrap().push(n)) };

        WORK.give(Box::new(move || {
            started.send(()).unwrap();
            held.recv_timeout(Duration::from_secs(30)).unwrap();
            DONE.lock().unwrap().push(1);
        }));
        begun.recv_timeout(Duration::from_secs(30)).unwrap();
        let before = Instant::now();
        for n in 2..=6 {
            WORK.give(job(n));
        }
        assert!(before.elapsed() < Duration::from_secs(5), "the first one is still held");
        release.send(()).unwrap();
        WORK.finish();
        assert_eq!(*DONE.lock().unwrap(), [1, 6]);

        WORK.give(job(7));
        WORK.finish();
        assert_eq!(*DONE.lock().unwrap(), [1, 6, 7], "a new thread after the last one ended");
    }
}
