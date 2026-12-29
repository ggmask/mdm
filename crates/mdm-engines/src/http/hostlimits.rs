use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Adaptive per-host connection limit tracker.
/// When a server rejects extra concurrent connections (`429`, `503`, post-probe `403`,
/// or connection resets), we remember the lower cap so future transfers stay fast
/// without hammering or getting banned by the host.
#[derive(Debug, Clone, Default)]
pub struct HostLimits {
    inner: Arc<Mutex<HashMap<String, u16>>>,
}

impl HostLimits {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn effective_limit(&self, host: &str, requested: u16, global_cap: u32) -> u16 {
        let mut cap = requested.max(1);
        if global_cap > 0 {
            cap = cap.min(global_cap.min(u16::MAX as u32) as u16).max(1);
        }
        let key = host.trim().to_ascii_lowercase();
        if let Ok(guard) = self.inner.lock()
            && let Some(&learned) = guard.get(&key)
        {
            cap = cap.min(learned.max(1));
        }
        cap
    }

    pub fn record_rejection(&self, host: &str, safe_active_count: u16) {
        let key = host.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        let safe = safe_active_count.max(1);
        if let Ok(mut guard) = self.inner.lock() {
            guard
                .entry(key)
                .and_modify(|v| *v = (*v).min(safe))
                .or_insert(safe);
        }
    }

    pub fn snapshot(&self) -> Vec<(String, u16)> {
        self.inner
            .lock()
            .map(|g| g.iter().map(|(k, v)| (k.clone(), *v)).collect())
            .unwrap_or_default()
    }

    pub fn reset_host(&self, host: &str) {
        let key = host.trim().to_ascii_lowercase();
        if let Ok(mut guard) = self.inner.lock() {
            guard.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_limits_caps_and_resets() {
        let hl = HostLimits::new();
        assert_eq!(hl.effective_limit("example.com", 16, 0), 16);
        hl.record_rejection("EXAMPLE.COM", 4);
        assert_eq!(hl.effective_limit("example.com", 16, 0), 4);
        assert_eq!(hl.effective_limit("example.com", 16, 2), 2);
        hl.reset_host("example.com");
        assert_eq!(hl.effective_limit("example.com", 16, 0), 16);
    }
}
