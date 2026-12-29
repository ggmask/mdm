use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Minimum remainder per half when splitting a segment (`512 KiB`, 4 KiB aligned).
pub const MIN_SPLIT_BYTES: u64 = 512 * 1024;
const ALIGN_BYTES: u64 = 4096;

#[derive(Debug)]
pub struct DynamicSegment {
    pub index: u16,
    pub start: u64,
    pub downloaded: Arc<AtomicU64>,
    /// Upper bound (inclusive). Other workers may shrink this via CAS when work-stealing.
    pub end: AtomicU64,
}

impl DynamicSegment {
    pub fn remaining(&self) -> u64 {
        let cur = self
            .start
            .saturating_add(self.downloaded.load(Ordering::Relaxed));
        let end = self.end.load(Ordering::Relaxed);
        if end >= cur {
            end.saturating_sub(cur).saturating_add(1)
        } else {
            0
        }
    }
}

/// Thread-safe work-stealing segment table (IDM/Prism style).
#[derive(Debug, Clone)]
pub struct WorkStealTable {
    segments: Arc<Mutex<Vec<Arc<DynamicSegment>>>>,
}

impl WorkStealTable {
    pub fn new(initial_ranges: Vec<(u64, u64, u64)>) -> Self {
        let segs = initial_ranges
            .into_iter()
            .enumerate()
            .map(|(i, (start, end, downloaded))| {
                Arc::new(DynamicSegment {
                    index: i as u16,
                    start,
                    downloaded: Arc::new(AtomicU64::new(downloaded)),
                    end: AtomicU64::new(end),
                })
            })
            .collect();
        Self {
            segments: Arc::new(Mutex::new(segs)),
        }
    }

    /// Attempts to split the largest remaining active segment at its 4 KiB-aligned midpoint.
    /// Returns the newly carved `DynamicSegment` `[mid + 1, old_end]` if successful.
    pub fn steal_largest(&self) -> Option<Arc<DynamicSegment>> {
        let mut guard = self.segments.lock().ok()?;
        let (victim, rem) = guard
            .iter()
            .map(|s| (s, s.remaining()))
            .max_by_key(|(_, rem)| *rem)?;
        if rem < MIN_SPLIT_BYTES * 2 {
            return None;
        }
        let cur_pos = victim
            .start
            .saturating_add(victim.downloaded.load(Ordering::Relaxed));
        let old_end = victim.end.load(Ordering::Relaxed);
        if old_end <= cur_pos {
            return None;
        }
        let half = (old_end - cur_pos) / 2;
        let aligned_half = (half / ALIGN_BYTES) * ALIGN_BYTES;
        if aligned_half < MIN_SPLIT_BYTES {
            return None;
        }
        let new_victim_end = cur_pos.saturating_add(aligned_half).saturating_sub(1);
        let stolen_start = new_victim_end.saturating_add(1);
        if stolen_start > old_end || new_victim_end < cur_pos {
            return None;
        }
        // CAS ensures we only shrink if another worker hasn't already shrunk `end`.
        if victim
            .end
            .compare_exchange(old_end, new_victim_end, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        let idx = guard.len() as u16;
        let stolen = Arc::new(DynamicSegment {
            index: idx,
            start: stolen_start,
            downloaded: Arc::new(AtomicU64::new(0)),
            end: AtomicU64::new(old_end),
        });
        guard.push(stolen.clone());
        Some(stolen)
    }

    pub fn get(&self, idx: usize) -> Option<Arc<DynamicSegment>> {
        self.segments.lock().ok()?.get(idx).cloned()
    }

    pub fn snapshot_ranges(&self) -> Vec<(u16, u64, u64, u64)> {
        self.segments
            .lock()
            .map(|g| {
                g.iter()
                    .map(|s| {
                        (
                            s.index,
                            s.start,
                            s.end.load(Ordering::Relaxed),
                            s.downloaded.load(Ordering::Relaxed),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Synchronizes live stolen segment bounds and downloaded counts into `DownloadSegment` rows.
    pub fn sync_to_segments(
        &self,
        segs: &mut Vec<mdm_models::DownloadSegment>,
        task_id: &str,
        mark_paused: bool,
    ) {
        let Ok(guard) = self.segments.lock() else {
            return;
        };
        for ds in guard.iter() {
            let idx = ds.index as usize;
            let end = ds.end.load(Ordering::Relaxed);
            let dl = ds.downloaded.load(Ordering::Relaxed);
            let total = if end >= ds.start {
                end.saturating_sub(ds.start).saturating_add(1)
            } else {
                0
            };
            if let Some(existing) = segs.get_mut(idx) {
                existing.end_byte = end;
                existing.downloaded_bytes = dl.min(total);
                if dl >= total && total > 0 {
                    existing.state = mdm_models::SegmentState::Completed;
                } else if mark_paused && existing.state == mdm_models::SegmentState::Downloading {
                    existing.state = mdm_models::SegmentState::Paused;
                }
            } else {
                segs.push(mdm_models::DownloadSegment {
                    id: 0,
                    task_id: task_id.to_string(),
                    segment_index: ds.index,
                    start_byte: ds.start,
                    end_byte: end,
                    downloaded_bytes: dl.min(total),
                    state: if dl >= total && total > 0 {
                        mdm_models::SegmentState::Completed
                    } else if mark_paused {
                        mdm_models::SegmentState::Paused
                    } else {
                        mdm_models::SegmentState::Downloading
                    },
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steal_splits_without_overlap_or_gaps() {
        let total = 4 * 1024 * 1024_u64;
        let table = WorkStealTable::new(vec![(0, total - 1, 0)]);
        let stolen = table.steal_largest().expect("should split 4 MiB range");
        let ranges = table.snapshot_ranges();
        assert_eq!(ranges.len(), 2);
        assert_eq!(ranges[0].1, 0);
        assert_eq!(ranges[0].2 + 1, stolen.start);
        assert_eq!(stolen.end.load(Ordering::Relaxed), total - 1);
        let covered = (ranges[0].2 - ranges[0].1 + 1) + (ranges[1].2 - ranges[1].1 + 1);
        assert_eq!(covered, total);
    }

    #[test]
    fn steal_refuses_small_range() {
        let table = WorkStealTable::new(vec![(0, 600 * 1024 - 1, 0)]);
        assert!(table.steal_largest().is_none());
    }
}
