//! Tickets and delta retirement share one lock. A ticket pins a logical batch
//! boundary until its worker finishes or the configured memory budget wins.
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

pub type Coordinate = (u64, u64);

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct BatchDelta {
    pub batch_id: u64,
    pub byte_size: usize,
    pub mid_to_article: Vec<(Vec<u8>, u64)>,
    pub loc_to_article: Vec<(Coordinate, u64)>,
}

impl BatchDelta {
    fn retained_bytes(&self) -> usize {
        self.byte_size.max(
            size_of::<Self>()
                + self.mid_to_article.capacity() * size_of::<(Vec<u8>, u64)>()
                + self.loc_to_article.capacity() * size_of::<(Coordinate, u64)>()
                + self
                    .mid_to_article
                    .iter()
                    .map(|(mid, _)| mid.capacity())
                    .sum::<usize>(),
        )
    }
}

/// Includes requested misses (None), so overlays only visit the worker's key set.
#[derive(Debug, Default)]
pub struct LookupResults {
    pub mid_to_article: HashMap<Vec<u8>, Option<u64>>,
    pub loc_to_article: HashMap<Coordinate, Option<u64>>,
}

impl LookupResults {
    /// Both keys must have been requested. An occupied coordinate conflicts
    /// with an unknown Message-ID as well as one belonging to another article.
    pub fn coordinate_conflict(&self, mid: &[u8], coordinate: Coordinate) -> Option<bool> {
        let incoming = self.mid_to_article.get(mid)?;
        let occupied = self.loc_to_article.get(&coordinate)?;
        Some(occupied.is_some() && occupied != incoming)
    }
}

#[derive(Clone, Debug)]
pub struct LookupTicket {
    pub ticket_id: u64,
    pub base_batch_id: u64,
    pub invalidation_flag: Arc<AtomicBool>,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum LookupTicketError {
    #[error("lookup ticket invalidated")]
    Invalidated,
    #[error("lookup ticket IDs exhausted")]
    Exhausted,
}

struct State {
    current: u64,
    last_ticket: u64,
    live: HashMap<u64, LookupTicket>,
    deltas: VecDeque<BatchDelta>,
    bytes: usize,
}

impl State {
    fn reset(&mut self, batch_id: u64) {
        self.invalidate_through(u64::MAX);
        self.deltas.clear();
        self.bytes = 0;
        self.current = batch_id;
    }

    fn invalidate_through(&mut self, batch_id: u64) {
        self.live.retain(|_, ticket| {
            if ticket.base_batch_id <= batch_id {
                ticket.invalidation_flag.store(true, Ordering::Release);
                false
            } else {
                true
            }
        });
    }
}

pub const DEFAULT_MAX_BATCHES: usize = 64;
pub const DEFAULT_MAX_BYTES: usize = 16 << 20;

pub struct LookupTicketBroker {
    state: Mutex<State>,
    max_batches: usize,
    max_bytes: usize,
}

impl Default for LookupTicketBroker {
    fn default() -> Self {
        Self::new(0, DEFAULT_MAX_BATCHES, DEFAULT_MAX_BYTES)
    }
}

impl LookupTicketBroker {
    pub fn new(base_batch_id: u64, max_batches: usize, max_bytes: usize) -> Self {
        Self {
            state: Mutex::new(State {
                current: base_batch_id,
                last_ticket: 0,
                live: HashMap::new(),
                deltas: VecDeque::new(),
                bytes: 0,
            }),
            max_batches,
            max_bytes,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("lookup broker poisoned")
    }

    pub fn issue_ticket(&self) -> Result<LookupTicket, LookupTicketError> {
        let mut state = self.lock();
        let id = state
            .last_ticket
            .checked_add(1)
            .ok_or(LookupTicketError::Exhausted)?;
        let ticket = LookupTicket {
            ticket_id: id,
            base_batch_id: state.current,
            invalidation_flag: Arc::new(AtomicBool::new(false)),
        };
        state.last_ticket = id;
        state.live.insert(id, ticket.clone());
        Ok(ticket)
    }

    pub fn release_ticket(&self, ticket_id: u64) {
        if let Some(ticket) = self.lock().live.remove(&ticket_id) {
            ticket.invalidation_flag.store(true, Ordering::Release);
        }
    }

    /// Validation is a point-in-time check. A batch published after it
    /// returns, but before the caller's own batch commits, is not reflected
    /// in `results`. Callers must validate and commit under the same hybrid
    /// writer guard: use `HybridCoordinator::commit_with_lookup`, which holds
    /// the guard across validation, payload derivation and the commit.
    pub fn validate_and_overlay(
        &self,
        ticket: &LookupTicket,
        results: &mut LookupResults,
    ) -> Result<(), LookupTicketError> {
        let state = self.lock();
        let live = state
            .live
            .get(&ticket.ticket_id)
            .ok_or(LookupTicketError::Invalidated)?;
        if live.base_batch_id != ticket.base_batch_id
            || !Arc::ptr_eq(&live.invalidation_flag, &ticket.invalidation_flag)
            || live.invalidation_flag.load(Ordering::Acquire)
        {
            return Err(LookupTicketError::Invalidated);
        }
        for delta in state
            .deltas
            .iter()
            .filter(|d| d.batch_id > ticket.base_batch_id)
        {
            for (mid, id) in &delta.mid_to_article {
                if let Some(found) = results.mid_to_article.get_mut(mid) {
                    *found = Some(*id);
                }
            }
            for (coordinate, id) in &delta.loc_to_article {
                if let Some(found) = results.loc_to_article.get_mut(coordinate) {
                    *found = Some(*id);
                }
            }
        }
        Ok(())
    }

    /// Rebase after startup, a deletion, or an ambiguous cleanup outcome.
    pub(super) fn reset(&self, batch_id: u64) {
        self.lock().reset(batch_id);
    }

    pub(super) fn publish(&self, mut delta: BatchDelta, rebase: bool) {
        let mut state = self.lock();
        if rebase {
            state.reset(delta.batch_id - 1);
        }
        debug_assert_eq!(state.current.checked_add(1), Some(delta.batch_id));
        delta.byte_size = delta.retained_bytes();
        while let Some(oldest) = state.deltas.front() {
            if state.deltas.len() < self.max_batches
                && delta.byte_size <= self.max_bytes - state.bytes
            {
                break;
            }
            let (id, bytes) = (oldest.batch_id, oldest.byte_size);
            state.invalidate_through(id);
            state.deltas.pop_front();
            state.bytes -= bytes;
        }
        state.current = delta.batch_id;
        if self.max_batches == 0 || delta.byte_size > self.max_bytes {
            state.invalidate_through(delta.batch_id);
            return;
        }
        state.bytes += delta.byte_size;
        state.deltas.push_back(delta);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::HashSet, thread};

    #[test]
    fn parallel_tickets_overlay_exact_mid_and_resolved_coordinates() {
        for workers in [1, 2, 4, 8] {
            let broker = LookupTicketBroker::new(40, 64, DEFAULT_MAX_BYTES);
            let tickets: Vec<_> = thread::scope(|scope| {
                (0..workers)
                    .map(|_| scope.spawn(|| broker.issue_ticket().unwrap()))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|h| h.join().unwrap())
                    .collect()
            });
            let ids: HashSet<_> = tickets.iter().map(|t| t.ticket_id).collect();
            assert_eq!(ids.len(), workers);
            broker.publish(
                BatchDelta {
                    batch_id: 41,
                    mid_to_article: vec![(b"<A>".to_vec(), 12)],
                    loc_to_article: vec![((3, 99), 12)],
                    ..Default::default()
                },
                false,
            );
            for ticket in tickets {
                assert_eq!(ticket.base_batch_id, 40);
                let mut result = LookupResults {
                    mid_to_article: [(b"<A>".to_vec(), None), (b"<a>".to_vec(), Some(7))].into(),
                    loc_to_article: [((3, 99), None)].into(),
                };
                broker.validate_and_overlay(&ticket, &mut result).unwrap();
                assert_eq!(result.coordinate_conflict(b"<A>", (3, 99)), Some(false));
                assert_eq!(result.coordinate_conflict(b"<a>", (3, 99)), Some(true));
                broker.release_ticket(ticket.ticket_id);
                assert_eq!(
                    broker.validate_and_overlay(&ticket, &mut result),
                    Err(LookupTicketError::Invalidated)
                );
            }
        }
    }

    #[test]
    fn count_and_byte_eviction_reject_late_results() {
        for (batches, bytes) in [(1, usize::MAX), (64, 1024)] {
            let broker = LookupTicketBroker::new(0, batches, bytes);
            let initial = broker.issue_ticket().unwrap();
            broker.publish(
                BatchDelta {
                    batch_id: 1,
                    byte_size: 600,
                    ..Default::default()
                },
                false,
            );
            let on_boundary = broker.issue_ticket().unwrap();
            assert!(!initial.invalidation_flag.load(Ordering::Acquire));
            broker.publish(
                BatchDelta {
                    batch_id: 2,
                    byte_size: 600,
                    ..Default::default()
                },
                false,
            );
            for ticket in [initial, on_boundary] {
                assert!(ticket.invalidation_flag.load(Ordering::Acquire));
                assert_eq!(
                    broker.validate_and_overlay(&ticket, &mut LookupResults::default()),
                    Err(LookupTicketError::Invalidated)
                );
            }
            let current = broker.issue_ticket().unwrap();
            broker
                .validate_and_overlay(&current, &mut LookupResults::default())
                .unwrap();
        }
        let broker = LookupTicketBroker::new(0, 64, 100);
        let ticket = broker.issue_ticket().unwrap();
        broker.publish(
            BatchDelta {
                batch_id: 1,
                mid_to_article: vec![(vec![0; 200], 1)],
                ..Default::default()
            },
            false,
        );
        assert!(ticket.invalidation_flag.load(Ordering::Acquire));
        assert!(broker.lock().deltas.is_empty());
    }
}
