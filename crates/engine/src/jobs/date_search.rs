//! Finding the article number for a date.
//!
//! Article numbers grow with time, but the only way to learn a date is to ask the
//! provider about an article, and a provider can take a second to answer for one
//! that nobody read recently. The search therefore spends few rounds rather than
//! few requests: it asks several connections at once, guesses positions from the
//! dates it already has, and shares every answer between both ends of a window.

use std::collections::BTreeMap;

/// Close enough: the window is widened by more than this anyway.
const SLACK_SECS: i64 = 600;
/// Span that one request can read in full to settle the exact article.
pub(super) const SCAN: u64 = 500;
/// Rounds after which the search settles for the bracket it has.
const MAX_ROUNDS: u32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Edge {
    /// The first article dated at or after the target.
    From,
    /// The article after the last one dated before the target.
    Before,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Request {
    /// The typical date of the first few articles from here on.
    Sample(u64),
    /// Every date in the span, to settle one target.
    Scan { target: usize, lo: u64, hi: u64 },
}

struct Target {
    date: i64,
    edge: Edge,
    result: Option<u64>,
    /// Distance of the outer guesses from the expected position, as a share of
    /// the bracket. Shrinks while the guesses are good.
    spread: f64,
    /// Spread guesses evenly because the last round narrowed too little.
    even: bool,
    /// Bound taken from a hole with no articles to ask about.
    limit: Option<u64>,
    /// Which side a lone guess should land on next.
    above: bool,
    /// Rounds in a row that narrowed the bracket too little.
    poor: u32,
}

struct Bracket {
    lo: u64,
    hi: u64,
    lo_date: Option<i64>,
    hi_date: Option<i64>,
}

impl Bracket {
    fn width(&self) -> u64 {
        self.hi.saturating_sub(self.lo)
    }
}

pub(crate) struct DateSearch {
    low: u64,
    high: u64,
    now: i64,
    /// Article number to date, for this group. Kept between searches.
    known: BTreeMap<u64, i64>,
    targets: Vec<Target>,
    rounds: u32,
}

impl DateSearch {
    pub fn new(
        (low, high): (u64, u64),
        now: i64,
        mut known: BTreeMap<u64, i64>,
        targets: &[(i64, Edge)],
    ) -> Self {
        known.retain(|n, _| (low..=high).contains(n));
        let targets = targets
            .iter()
            .map(|&(date, edge)| Target {
                date,
                edge,
                result: None,
                spread: 1.0 / 16.0,
                even: false,
                limit: None,
                above: false,
                poor: 0,
            })
            .collect();
        let mut search = Self {
            low,
            high,
            now,
            known,
            targets,
            rounds: 0,
        };
        search.settle();
        search
    }

    /// Continue this search, or start another one in the same group with the
    /// dates it found. The group may have grown since.
    pub fn resume(mut self, range: (u64, u64), now: i64, targets: &[(i64, Edge)]) -> Self {
        let same = self.targets.iter().map(|t| (t.date, t.edge));
        if !same.eq(targets.iter().copied()) {
            return Self::new(range, now, self.known, targets);
        }
        let old_high = self.high;
        (self.low, self.high) = range;
        self.now = now;
        self.known.retain(|n, _| (range.0..=range.1).contains(n));
        for target in &mut self.targets {
            target.result = target.result.filter(|&n| n <= old_high && n >= range.0);
        }
        self.settle();
        self
    }

    /// Article for each target, in `low..=high + 1`, once all are settled.
    pub fn results(&self) -> Option<Vec<u64>> {
        self.targets.iter().map(|t| t.result).collect()
    }

    /// Rough share of the work done, from 0 to 1.
    pub fn progress(&self) -> f64 {
        let whole = ((self.high - self.low + 1) as f64 / SCAN as f64)
            .ln()
            .max(1.0);
        let left: f64 = self
            .targets
            .iter()
            .filter(|t| t.result.is_none())
            .map(|t| {
                let width = self.bracket(t).width().max(1) as f64;
                ((width / SCAN as f64).ln() / whole).clamp(0.0, 1.0)
            })
            .sum();
        1.0 - left / self.targets.len().max(1) as f64
    }

    fn bracket(&self, target: &Target) -> Bracket {
        let above = self.known.iter().find(|(_, date)| **date >= target.date);
        let (mut hi, mut hi_date) = match above {
            Some((&n, &date)) => (n, Some(date)),
            None => (self.high + 1, Some(self.now.max(target.date))),
        };
        let below = |hi: u64| {
            let mut older = self.known.range(..hi).rev();
            older.find(|(_, date)| **date < target.date)
        };
        let (mut lo, mut lo_date) = match below(hi) {
            Some((&n, &date)) => (n, Some(date)),
            None => (self.low.min(hi), None),
        };
        if let Some(limit) = target.limit.filter(|n| (lo + 1..hi).contains(n)) {
            match target.edge {
                Edge::From => (hi, hi_date) = (limit, None),
                Edge::Before => (lo, lo_date) = (limit, None),
            }
        }
        Bracket {
            lo,
            hi,
            lo_date,
            hi_date,
        }
    }

    /// Settle targets whose bracket is good enough. Both choices err towards a
    /// wider window.
    fn settle(&mut self) {
        for i in 0..self.targets.len() {
            let target = &self.targets[i];
            if target.result.is_some() || self.known.is_empty() && self.rounds == 0 {
                continue;
            }
            let b = self.bracket(target);
            let close = match (b.lo_date, b.hi_date) {
                (Some(lo), Some(hi)) => hi - lo <= SLACK_SECS,
                _ => false,
            };
            if close || b.width() == 0 || self.rounds >= MAX_ROUNDS {
                self.targets[i].result = Some(match self.targets[i].edge {
                    Edge::From => b.lo,
                    Edge::Before => b.hi,
                });
            }
        }
    }

    /// What to ask next, all at once, on up to `connections` connections.
    pub fn round(&mut self, connections: usize) -> Vec<Request> {
        if self.known.is_empty() && self.rounds == 0 {
            let last = self.high.saturating_sub(99).max(self.low);
            let mut ends = vec![Request::Sample(self.low), Request::Sample(last)];
            ends.dedup();
            return ends;
        }
        let open: Vec<usize> = (0..self.targets.len())
            .filter(|&i| self.targets[i].result.is_none())
            .collect();
        // Guesses work best in pairs, one on each side. With too few connections
        // for that, finish one target first; its answers help the other.
        let served = open.len().min((connections / 2).max(1));
        let each = connections / served.max(1);
        let mut requests = Vec::new();
        for &i in &open[..served] {
            let b = self.bracket(&self.targets[i]);
            if b.width() <= SCAN {
                // Neighbours may be slightly out of order.
                let (lo, hi) = (b.lo.saturating_sub(100), b.hi + 100);
                requests.push(Request::Scan {
                    target: i,
                    lo: lo.max(self.low),
                    hi: hi.min(self.high),
                });
                continue;
            }
            for point in self.guesses(&self.targets[i], &b, each) {
                let sample = Request::Sample(point);
                if !requests.contains(&sample) {
                    requests.push(sample);
                }
            }
        }
        requests
    }

    fn guesses(&self, target: &Target, b: &Bracket, count: usize) -> Vec<u64> {
        let width = b.width() as f64;
        let expected = match (b.lo_date, b.hi_date) {
            (Some(lo), Some(hi)) if hi > lo && !target.even => {
                (target.date - lo) as f64 / (hi - lo) as f64
            }
            _ => {
                return (1..=count)
                    .map(|i| b.lo + (width * i as f64 / (count + 1) as f64) as u64)
                    .collect();
            }
        };
        let step = target.spread;
        let offsets: Vec<f64> = match count {
            1 if target.above => vec![step],
            1 => vec![-step],
            2 => vec![-step, step],
            3 => vec![-step, 0.0, step],
            _ => (0..count / 2)
                .flat_map(|i| {
                    let far = step * 4f64.powi(i as i32);
                    [-far, far]
                })
                .collect(),
        };
        let mut points: Vec<u64> = offsets
            .into_iter()
            .map(|offset| {
                let at = b.lo + (width * (expected + offset).clamp(0.0, 1.0)) as u64;
                at.clamp(b.lo + 1, b.hi - 1)
            })
            .collect();
        points.sort_unstable();
        points.dedup();
        points
    }

    /// Take the answers of one round. A sample is `(asked, found)`, where `found`
    /// is the first dated article from there on and its typical date.
    pub fn answer(
        &mut self,
        samples: &[(u64, Option<(u64, i64)>)],
        scans: &[(usize, Vec<(u64, i64)>)],
    ) {
        let before: Vec<Bracket> = self.targets.iter().map(|t| self.bracket(t)).collect();
        for &(asked, found) in samples {
            if let Some((number, date)) = found {
                // Nothing lies between the two numbers.
                self.known.insert(asked, date);
                self.known.insert(number, date);
            }
        }
        self.rounds += 1;
        for (i, dated) in scans {
            let b = &before[*i];
            let target = &mut self.targets[*i];
            target.result = Some(match target.edge {
                Edge::From => dated
                    .iter()
                    .find(|a| a.1 >= target.date)
                    .map_or(b.hi, |a| a.0),
                Edge::Before => dated
                    .iter()
                    .rev()
                    .find(|a| a.1 < target.date)
                    .map_or(b.lo, |a| a.0 + 1),
            });
        }
        for (i, old) in before.iter().enumerate() {
            let new = self.bracket(&self.targets[i]);
            let holes = samples
                .iter()
                .filter(|(n, found)| found.is_none() && (new.lo + 1..new.hi).contains(n))
                .map(|(n, _)| *n);
            let target = &mut self.targets[i];
            if new.width() >= old.width() {
                // Only holes were asked about: err towards a wider window.
                target.limit = match target.edge {
                    Edge::From => holes.min(),
                    Edge::Before => holes.max(),
                }
                .or(target.limit);
            }
            let narrowed = old.width() as f64 / new.width().max(1) as f64;
            let (rose, fell) = (new.lo > old.lo, new.hi < old.hi);
            if !rose && !fell {
                // Do not ask the same question again.
                if samples.iter().any(|s| (old.lo..=old.hi).contains(&s.0)) {
                    target.even = !target.even;
                    target.spread = (target.spread * 2.0).min(0.25);
                }
                continue;
            }
            let lone = samples.len() == 1;
            let good = if lone {
                fell == target.above
            } else {
                rose && fell
            };
            target.above = !fell;
            target.poor = if narrowed < 2.0 { target.poor + 1 } else { 0 };
            target.even = target.poor > u32::from(lone) * 2;
            if target.even {
                target.poor = 0;
            }
            target.spread = if good {
                (target.spread / 4.0).max(1.0 / 1024.0)
            } else {
                (target.spread * 2.0).min(0.25)
            };
        }
        self.settle();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_797_900_000;

    /// A group whose traffic grew for 16 years, with a daily rhythm. Returns the
    /// date of an article.
    fn date_of(number: u64, high: u64) -> i64 {
        let years = 16.0;
        let growth = 4.0f64;
        let share = number as f64 / high as f64;
        // Inverse of (e^(g t) - 1) / (e^g - 1).
        let t = ((share * (growth.exp() - 1.0)) + 1.0).ln() / growth;
        let secs = t * years * 365.25 * DAY as f64;
        let rhythm = (secs / DAY as f64 * std::f64::consts::TAU).sin() * 7_000.0;
        NOW - (years * 365.25 * DAY as f64) as i64 + (secs + rhythm) as i64
    }

    /// Rounds needed, checking that the result is right.
    fn run(search: &mut DateSearch, high: u64, connections: usize, targets: &[(i64, Edge)]) -> u32 {
        let mut rounds = 0;
        while search.results().is_none() {
            let (mut samples, mut scans) = (Vec::new(), Vec::new());
            let requests = search.round(connections);
            // Requests beyond the connections wait for a second turn.
            rounds += requests.len().div_ceil(connections) as u32;
            for request in requests {
                match request {
                    Request::Sample(n) => samples.push((n, Some((n, date_of(n, high))))),
                    Request::Scan { target, lo, hi } => {
                        scans.push((target, (lo..=hi).map(|n| (n, date_of(n, high))).collect()));
                    }
                }
            }
            search.answer(&samples, &scans);
        }
        for (&found, &(date, edge)) in search.results().unwrap().iter().zip(targets) {
            let at = date_of(found.min(high), high);
            // The daily rhythm makes dates locally steep but never reversed.
            match edge {
                Edge::From => assert!((date - 700..=date + 60).contains(&at), "{}", at - date),
                Edge::Before => assert!((date - 60..=date + 700).contains(&at), "{}", at - date),
            }
        }
        rounds
    }

    /// Eweka takes about a second per small request on boneless, with 174 billion
    /// articles. One halving at a time took over 45 seconds.
    #[test]
    fn a_day_among_174_billion_articles_takes_few_rounds() {
        const HIGH: u64 = 174_200_000_000;
        const SECONDS_PER_ROUND: u32 = 1;
        for days_ago in [2, 40, 900, 4_000] {
            let targets = [
                (NOW - days_ago * DAY, Edge::From),
                (NOW - (days_ago - 1) * DAY, Edge::Before),
            ];
            for (connections, limit) in [(4, 10), (2, 14), (1, 16)] {
                let mut search = DateSearch::new((1, HIGH), NOW, BTreeMap::new(), &targets);
                let seconds = run(&mut search, HIGH, connections, &targets) * SECONDS_PER_ROUND;
                assert!(
                    seconds <= limit,
                    "{days_ago} days ago on {connections} connections: {seconds} s"
                );
                // The answers are kept, so starting the crawl asks nothing again.
                let mut again = search.resume((1, HIGH + 9_000), NOW, &targets);
                assert_eq!(run(&mut again, HIGH, connections, &targets), 0);
            }
        }
    }

    #[test]
    fn targets_outside_the_group_settle_at_its_ends() {
        let targets = [(0, Edge::From), (NOW + DAY, Edge::Before)];
        let mut search = DateSearch::new((5, 90_000), NOW, BTreeMap::new(), &targets);
        while search.results().is_none() {
            let (mut samples, mut scans) = (Vec::new(), Vec::new());
            for request in search.round(4) {
                match request {
                    Request::Sample(n) => samples.push((n, Some((n, date_of(n, 90_000))))),
                    Request::Scan { target, lo, hi } => {
                        scans.push((target, (lo..=hi).map(|n| (n, date_of(n, 90_000))).collect()))
                    }
                }
            }
            search.answer(&samples, &scans);
        }
        assert_eq!(search.results().unwrap(), [5, 90_001]);
    }
}
