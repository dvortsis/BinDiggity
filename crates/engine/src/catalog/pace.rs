//! How much a long write takes at a time.
//!
//! Only one write can go on at once, so whoever pauses a crawl or moves a download waits for the
//! batch that is being written. How long a batch takes depends on the drive and on how much of
//! the catalog is in memory, from thousands of posts in a moment to a few hundred in a second.
//! So each batch is as large as the last one says that it may be.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// One batch may keep the others waiting for about this long.
const HOLD: Duration = Duration::from_millis(750);

pub(crate) struct Pace {
    next: AtomicUsize,
    least: usize,
    most: usize,
}

impl Pace {
    pub const fn new(least: usize, first: usize, most: usize) -> Self {
        Self {
            next: AtomicUsize::new(first),
            least,
            most,
        }
    }

    /// How much the next batch may take.
    pub fn next(&self) -> usize {
        self.next.load(Ordering::Relaxed)
    }

    /// A batch of this size has kept the writer for this long.
    pub fn took(&self, size: usize, held: Duration) {
        if size == 0 {
            return;
        }
        let allowed = self.next();
        let fits = size as f64 * HOLD.as_secs_f64() / held.as_secs_f64().max(0.001);
        let fits = fits as usize;
        // A small batch says little about a large one. It only counts if it was slow itself.
        if fits > allowed && size < allowed / 2 {
            return;
        }
        // One slow or quick moment does not change everything.
        let next = fits.clamp(allowed / 4, allowed.saturating_mul(2));
        self.next
            .store(next.clamp(self.least, self.most), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batches_follow_the_speed_of_the_drive() {
        let pace = Pace::new(100, 4_000, 25_000);
        let writes = |per_second: f64, times: usize| {
            for _ in 0..times {
                let size = pace.next();
                pace.took(size, Duration::from_secs_f64(size as f64 / per_second));
            }
            pace.next()
        };
        assert_eq!(writes(100_000.0, 5), 25_000);
        // Then most of the catalog is no longer in memory.
        let slow = writes(1_000.0, 5);
        assert!((700..=800).contains(&slow), "{slow}");
        assert_eq!(writes(10.0, 5), 100, "it always gets on");
        // A few posts between others say nothing about the drive.
        pace.took(1, Duration::from_micros(10));
        assert_eq!(pace.next(), 100);
        assert_eq!(writes(100_000.0, 1), 200);
    }
}
