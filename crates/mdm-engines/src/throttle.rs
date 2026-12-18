use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

/// Thread-safe, livelock-free async token-bucket rate limiter (0 = unlimited).
#[derive(Clone)]
pub struct BandwidthLimiter {
    limit_bps: Arc<AtomicU64>,
    /// Ensures FIFO fairness across concurrent segment workers so multiple connections
    /// never starve each other waiting for tokens.
    fifo_gate: Arc<Mutex<()>>,
    state: Arc<Mutex<BucketState>>,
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
            fifo_gate: Arc::new(Mutex::new(())),
            state: Arc::new(Mutex::new(BucketState {
                tokens: val as f64,
                last_refill: Instant::now(),
            })),
        }
    }

    pub fn set_limit(&self, limit_bps: Option<u64>) {
        self.limit_bps
            .store(limit_bps.unwrap_or(0), Ordering::Relaxed);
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
        let _turn = self.fifo_gate.lock().await;
        while bytes > 0 {
            let rate = self.limit_bps.load(Ordering::Relaxed);
            if rate == 0 {
                return;
            }
            let max_step = (rate as usize).clamp(4096, 32_768);
            let step = bytes.min(max_step);
            let needed = step as f64;

            let wait_time = {
                let mut guard = self.state.lock().await;
                let now = Instant::now();
                let elapsed = now.duration_since(guard.last_refill).as_secs_f64();
                let cap = (rate as f64).max(65_536.0);
                guard.tokens = (guard.tokens + elapsed * rate as f64).min(cap);
                guard.last_refill = now;

                if guard.tokens >= needed {
                    guard.tokens -= needed;
                    bytes -= step;
                    continue;
                }
                let deficit = needed - guard.tokens;
                Duration::from_secs_f64((deficit / rate as f64).clamp(0.002, 0.5))
            };
            tokio::time::sleep(wait_time).await;
        }
    }
}
