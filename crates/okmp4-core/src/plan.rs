//! Tracks which bytes are missing and hands them out to workers.
//!
//! When there is no unassigned work left, the largest running segment is split
//! in half, so that one slow connection cannot hold up the end of a download.

use serde::{Deserialize, Serialize};

/// Below this size, another request costs more than it saves.
pub(crate) const MIN_SPLIT: u64 = 1024 * 1024;

/// A half-open byte range that is still missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Missing {
    pub start: u64,
    pub end: u64,
}

#[derive(Debug)]
struct Segment {
    /// Everything before this is on disk.
    done: u64,
    /// Everything before this has been handed to a write. Splits only happen
    /// past this point, so an in-flight write is never given to someone else.
    claimed: u64,
    end: u64,
    active: bool,
}

#[derive(Debug)]
pub(crate) struct Plan {
    total: u64,
    segments: Vec<Segment>,
}

/// Permission to write `len` bytes at `offset`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Claim {
    pub offset: u64,
    pub len: usize,
}

impl Plan {
    #[cfg(test)]
    pub fn new(total: u64) -> Self {
        Self::resume(
            total,
            &[Missing {
                start: 0,
                end: total,
            }],
        )
    }

    pub fn resume(total: u64, missing: &[Missing]) -> Self {
        let segments = missing
            .iter()
            .filter(|m| m.start < m.end)
            .map(|m| Segment {
                done: m.start,
                claimed: m.start,
                end: m.end,
                active: false,
            })
            .collect();
        Self { total, segments }
    }

    /// Assigns work to a new worker, or returns `None` if there is not enough
    /// left to be worth another connection.
    pub fn take(&mut self) -> Option<(usize, Missing)> {
        let idle = (0..self.segments.len())
            .filter(|&i| !self.segments[i].active && self.segments[i].done < self.segments[i].end)
            .max_by_key(|&i| self.segments[i].end - self.segments[i].done);
        let id = match idle {
            Some(id) => id,
            None => self.split()?,
        };
        let s = &mut self.segments[id];
        s.active = true;
        s.claimed = s.done;
        Some((
            id,
            Missing {
                start: s.done,
                end: s.end,
            },
        ))
    }

    /// Divides unassigned work so that `n` workers start evenly.
    pub fn spread(&mut self, n: usize) {
        while self.segments.len() < n && self.split().is_some() {}
    }

    fn split(&mut self) -> Option<usize> {
        let s = self
            .segments
            .iter_mut()
            .max_by_key(|s| s.end.saturating_sub(s.claimed))?;
        let left = s.end.saturating_sub(s.claimed);
        if left < 2 * MIN_SPLIT {
            return None;
        }
        let middle = s.claimed + left / 2;
        let end = std::mem::replace(&mut s.end, middle);
        self.segments.push(Segment {
            done: middle,
            claimed: middle,
            end,
            active: false,
        });
        Some(self.segments.len() - 1)
    }

    /// Reserves up to `len` bytes of a segment for writing. The result is
    /// shorter, or empty, when the end of the segment was given away.
    pub fn claim(&mut self, id: usize, len: usize) -> Claim {
        let s = &mut self.segments[id];
        let len = (s.end - s.claimed).min(len as u64);
        let offset = s.claimed;
        s.claimed += len;
        Claim {
            offset,
            len: len as usize,
        }
    }

    /// Records that everything claimed is on disk. Returns whether the segment
    /// is complete.
    pub fn commit(&mut self, id: usize) -> bool {
        let s = &mut self.segments[id];
        s.done = s.claimed;
        s.done == s.end
    }

    /// The worker stopped, finished or not.
    pub fn release(&mut self, id: usize) {
        self.segments[id].active = false;
    }

    pub fn downloaded(&self) -> u64 {
        self.total - self.missing().iter().map(|m| m.end - m.start).sum::<u64>()
    }

    pub fn missing(&self) -> Vec<Missing> {
        self.segments
            .iter()
            .filter(|s| s.done < s.end)
            .map(|s| Missing {
                start: s.done,
                end: s.end,
            })
            .collect()
    }

    pub fn is_complete(&self) -> bool {
        self.segments.iter().all(|s| s.done == s.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    #[test]
    fn splits_the_largest_running_segment() {
        let mut p = Plan::new(16 * MB);
        let (a, first) = p.take().unwrap();
        assert_eq!(
            first,
            Missing {
                start: 0,
                end: 16 * MB
            }
        );
        p.claim(a, 4 * MB as usize);
        p.commit(a);
        let (_, second) = p.take().unwrap();
        assert_eq!(
            second,
            Missing {
                start: 10 * MB,
                end: 16 * MB
            }
        );
        // The first worker now stops at the split point.
        let c = p.claim(a, 100 * MB as usize);
        assert_eq!((c.offset, c.len as u64), (4 * MB, 6 * MB));
        assert!(p.commit(a));
        assert_eq!(p.claim(a, 1).len, 0);
    }

    #[test]
    fn never_splits_into_an_uncommitted_write() {
        let mut p = Plan::new(4 * MB);
        let (a, _) = p.take().unwrap();
        p.claim(a, 3 * MB as usize);
        assert!(p.take().is_none());
        // Uncommitted bytes still count as missing.
        assert_eq!(p.downloaded(), 0);
    }

    #[test]
    fn released_work_is_retried_from_the_last_commit() {
        let mut p = Plan::new(MB);
        let (a, _) = p.take().unwrap();
        p.claim(a, 10);
        p.commit(a);
        p.claim(a, 10);
        p.release(a);
        assert_eq!(p.take().unwrap().1.start, 10);
    }

    #[test]
    fn round_trips_through_missing() {
        let mut p = Plan::new(8 * MB);
        p.spread(4);
        let (a, _) = p.take().unwrap();
        p.claim(a, 100);
        p.commit(a);
        let q = Plan::resume(8 * MB, &p.missing());
        assert_eq!(q.downloaded(), 100);
        assert!(!q.is_complete());
    }
}
