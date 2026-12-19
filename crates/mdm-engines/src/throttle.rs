use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, Notify};

/// Thread-safe, livelock-free async token-bucket rate limiter (0 = unlimited).
/// Never holds a mutex across `tokio::time::sleep` and wakes waiters immediately
/// via `Notify` when limits are raised or removed.
#[derive(Clone)]
pub struct BandwidthLimiter {
    limit_bps: Arc<AtomicU64>,
    state: Arc<Mutex<BucketState>>,
    notify: Arc<Notify>,
}

struct BucketState {
    tokens: f64,
    last_refill: Instant,
}

impl BandwidthLimiter {
    pub fn new(limit_bps: Option<u64>) -> Self {
        let val = limit_bps.unwrap_or(0);
        Self {
            limit_bps: Arc::new(AtomicU64::new(val)),
            state: Arc::new(Mutex::new(BucketState {
                tokens: val as f64,
                last_refill: Instant::now(),
            })),
            notify: Arc::new(Notify::new()),
        }
    }

    pub fn set_limit(&self, limit_bps: Option<u64>) {
        let next = limit_bps.unwrap_or(0);
        self.limit_bps.store(next, Ordering::Relaxed);
        // Wake sleeping waiters immediately so raised/unlimited caps take effect without delay.
        self.notify.notify_waiters();
    }

    pub fn get_limit(&self) -> Option<u64> {
        let v = self.limit_bps.load(Ordering::Relaxed);
        if v == 0 { None } else { Some(v) }
    }

    /// Consumes `bytes` from the bucket, sleeping asynchronously if rate limit is exceeded.
    pub async fn acquire(&self, mut bytes: usize) {
        if bytes == 0 || self.limit_bps.load(Ordering::Relaxed) == 0 {
            return;
        }
        while bytes > 0 {
            let rate = self.limit_bps.load(Ordering::Relaxed);
            if rate == 0 {
                return;
            }
            // Scale step size smoothly so very low limits (<4 KiB/s) do not stall for tens of seconds.
            let max_step = (rate as usize / 4).clamp(64, 32_768);
            let step = bytes.min(max_step);
            let needed = step as f64;

            let notified = self.notify.notified();
            let wait_time = {
                let mut guard = self.state.lock().await;
                let now = Instant::now();
                let elapsed = now.duration_since(guard.last_refill).as_secs_f64();
                let cap = (rate as f64).max(max_step as f64);
                guard.tokens = (guard.tokens + elapsed * rate as f64).min(cap);
                guard.last_refill = now;

                if guard.tokens >= needed {
                    guard.tokens -= needed;
                    bytes -= step;
                    continue;
                }
                let deficit = needed - guard.tokens;
                Duration::from_secs_f64((deficit / rate as f64).clamp(0.002, 0.25))
            };
            tokio::select! {
                _ = tokio::time::sleep(wait_time) => {}
                _ = notified => {}
            }
        }
    }
}
