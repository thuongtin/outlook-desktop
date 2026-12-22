//! One background thread that runs jobs in the order they were submitted.

use std::io;
use std::sync::mpsc::{SendError, Sender, channel};
use std::sync::{Mutex, PoisonError};

pub(super) type Job = Box<dyn FnOnce() + Send>;
type Spawn = fn(Job) -> io::Result<()>;

pub(super) struct SerialQueue {
    sender: Mutex<Option<Sender<Job>>>,
    spawn: Spawn,
}

impl SerialQueue {
    pub(super) const fn new(spawn: Spawn) -> Self {
        Self {
            sender: Mutex::new(None),
            spawn,
        }
    }

    /// Starts the thread on first use, and again if it died or never started.
    /// On error the job was dropped without running.
    pub(super) fn submit(&self, job: Job) -> io::Result<()> {
        let mut sender = self.sender.lock().unwrap_or_else(PoisonError::into_inner);
        let job = match sender.as_ref() {
            Some(current) => match current.send(job) {
                Ok(()) => return Ok(()),
                Err(SendError(job)) => job,
            },
            None => job,
        };
        let (next, jobs) = channel::<Job>();
        (self.spawn)(Box::new(move || jobs.into_iter().for_each(|job| job())))?;
        next.send(job)
            .map_err(|_| io::Error::other("worker thread stopped"))?;
        *sender = Some(next);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    fn spawn(work: Job) -> io::Result<()> {
        std::thread::Builder::new().spawn(work).map(drop)
    }

    #[test]
    fn jobs_run_off_the_caller_thread_in_submission_order() {
        let queue = SerialQueue::new(spawn);
        let (done, seen) = channel();
        for n in 0..20 {
            let done = done.clone();
            queue
                .submit(Box::new(move || {
                    let _ = done.send((n, std::thread::current().id()));
                }))
                .unwrap();
        }
        let ran: Vec<_> = (0..20)
            .map(|_| seen.recv_timeout(Duration::from_secs(5)).unwrap())
            .collect();
        assert!(ran.iter().map(|(n, _)| *n).eq(0..20));
        assert!(
            ran.iter()
                .all(|(_, id)| *id == ran[0].1 && *id != std::thread::current().id())
        );
    }

    #[test]
    fn a_thread_that_cannot_start_is_reported_to_the_caller() {
        let queue = SerialQueue::new(|_| Err(io::Error::other("no threads")));
        let error = queue.submit(Box::new(|| {})).unwrap_err();
        assert_eq!(error.to_string(), "no threads");
    }
}
