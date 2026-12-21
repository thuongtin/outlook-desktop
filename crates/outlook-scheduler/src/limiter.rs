use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use outlook_core::model::{MAX_CONCURRENT_THREADS, MIN_CONCURRENT_THREADS};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Dynamically resizable global concurrency limiter (`1..=64`).
///
/// Increasing the limit immediately adds semaphore permits. Decreasing the limit
/// immediately consumes available idle permits and smoothly drains any remaining
/// excess as in-flight tasks finish without cancelling active network calls.
pub struct ConcurrencyLimiter {
    semaphore: Arc<Semaphore>,
    state: Mutex<LimiterState>,
    active: AtomicUsize,
}

struct LimiterState {
    limit: usize,
    pending_drain: usize,
}

pub struct ConcurrencyPermit {
    limiter: Arc<ConcurrencyLimiter>,
    permit: Option<OwnedSemaphorePermit>,
}

impl ConcurrencyLimiter {
    pub fn new(initial_limit: usize) -> Arc<Self> {
        let clamped = initial_limit.clamp(MIN_CONCURRENT_THREADS, MAX_CONCURRENT_THREADS);
        Arc::new(Self {
            semaphore: Arc::new(Semaphore::new(clamped)),
            state: Mutex::new(LimiterState {
                limit: clamped,
                pending_drain: 0,
            }),
            active: AtomicUsize::new(0),
        })
    }

    pub fn limit(&self) -> usize {
        self.state.lock().expect("limiter mutex poisoned").limit
    }

    pub fn active(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    pub fn set_limit(&self, new_limit: usize) -> usize {
        let clamped = new_limit.clamp(MIN_CONCURRENT_THREADS, MAX_CONCURRENT_THREADS);
        let mut st = self.state.lock().expect("limiter mutex poisoned");
        if clamped == st.limit {
            return clamped;
        }
        if clamped > st.limit {
            let delta = clamped - st.limit;
            if st.pending_drain >= delta {
                st.pending_drain -= delta;
            } else {
                let add = delta - st.pending_drain;
                st.pending_drain = 0;
                self.semaphore.add_permits(add);
            }
        } else {
            let mut to_remove = st.limit - clamped;
            while to_remove > 0 {
                match self.semaphore.clone().try_acquire_owned() {
                    Ok(permit) => {
                        permit.forget();
                        to_remove -= 1;
                    }
                    Err(_) => break,
                }
            }
            st.pending_drain += to_remove;
        }
        st.limit = clamped;
        clamped
    }

    pub async fn acquire(self: &Arc<Self>) -> ConcurrencyPermit {
        loop {
            let permit = self
                .semaphore
                .clone()
                .acquire_owned()
                .await
                .expect("concurrency semaphore closed");
            // If a shrink is still draining, consume this permit and wait for the next one.
            let should_drain = {
                let mut st = self.state.lock().expect("limiter mutex poisoned");
                if st.pending_drain > 0 {
                    st.pending_drain -= 1;
                    true
                } else {
                    false
                }
            };
            if should_drain {
                permit.forget();
                continue;
            }
            self.active.fetch_add(1, Ordering::SeqCst);
            return ConcurrencyPermit {
                limiter: self.clone(),
                permit: Some(permit),
            };
        }
    }
}

impl Drop for ConcurrencyPermit {
    fn drop(&mut self) {
        self.limiter.active.fetch_sub(1, Ordering::SeqCst);
        if let Some(permit) = self.permit.take() {
            let should_drain = {
                let mut st = self.limiter.state.lock().expect("limiter mutex poisoned");
                if st.pending_drain > 0 {
                    st.pending_drain -= 1;
                    true
                } else {
                    false
                }
            };
            if should_drain {
                permit.forget();
            } else {
                drop(permit);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;

    #[tokio::test]
    async fn never_exceeds_configured_limit_across_many_tasks() {
        let limiter = ConcurrencyLimiter::new(4);
        let peak = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..40 {
            let lim = limiter.clone();
            let pk = peak.clone();
            handles.push(tokio::spawn(async move {
                let _p = lim.acquire().await;
                let now = lim.active();
                pk.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }));
        }
        for h in handles {
            h.await.unwrap();
        }
        assert!(peak.load(Ordering::SeqCst) <= 4);
        assert_eq!(limiter.active(), 0);
    }

    #[tokio::test]
    async fn dynamic_resize_up_and_down_preserves_exact_permit_accounting() {
        let limiter = ConcurrencyLimiter::new(6);
        let p1 = limiter.acquire().await;
        let p2 = limiter.acquire().await;
        let p3 = limiter.acquire().await;
        assert_eq!(limiter.active(), 3);

        // Shrink below active count: idle 3 drained immediately, 1 queued in pending_drain.
        limiter.set_limit(2);
        assert_eq!(limiter.limit(), 2);

        drop(p1); // drains pending_drain -> active becomes 2, semaphore has 0 free.
        assert_eq!(limiter.active(), 2);
        drop(p2); // returns 1 permit -> active 1, semaphore has 1 free.
        drop(p3); // returns 1 permit -> active 0, semaphore has 2 free.

        let a = limiter.acquire().await;
        let b = limiter.acquire().await;
        assert_eq!(limiter.active(), 2);
        // Third acquire must block until limit grows or permit drops.
        assert!(
            tokio::time::timeout(Duration::from_millis(25), limiter.acquire())
                .await
                .is_err()
        );

        limiter.set_limit(3);
        let c = tokio::time::timeout(Duration::from_millis(100), limiter.acquire())
            .await
            .expect("grow adds permit");
        assert_eq!(limiter.active(), 3);
        drop((a, b, c));
        assert_eq!(limiter.active(), 0);
    }

    proptest! {
        #[test]
        fn arbitrary_resize_sequence_always_preserves_exact_capacity(
            initial in 1usize..=16,
            steps in prop::collection::vec(1usize..=24, 1..25)
        ) {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let lim = ConcurrencyLimiter::new(initial);
                for target in steps {
                    lim.set_limit(target);
                }
                let final_limit = lim.limit();
                let mut permits = Vec::new();
                for _ in 0..final_limit {
                    permits.push(lim.acquire().await);
                }
                assert_eq!(lim.active(), final_limit);
                assert!(
                    tokio::time::timeout(Duration::from_millis(10), lim.acquire())
                        .await
                        .is_err()
                );
                drop(permits);
                assert_eq!(lim.active(), 0);
            });
        }
    }
}
