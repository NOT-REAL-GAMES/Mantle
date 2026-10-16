//! Heap-local mark bits avoid a second lookup table during collection. Object
//! handles remain sparse realm identities; scratch space never follows the
//! largest historical handle. Sweep resets marks before the next collection.
use super::{HeapEntry, JsPropertyKey, JsValue};
use std::borrow::Borrow;
use std::collections::BTreeMap;

struct MarkedEntry {
    entry: HeapEntry,
    marked: bool,
}

pub(super) const MARK_BYTES: usize =
    std::mem::size_of::<MarkedEntry>() - std::mem::size_of::<HeapEntry>();

#[derive(Default)]
pub(super) struct Heap {
    entries: BTreeMap<u64, MarkedEntry>,
}

impl Heap {
    pub(super) fn get(&self, id: &u64) -> Option<&HeapEntry> {
        self.entries.get(id).map(|slot| &slot.entry)
    }

    pub(super) fn get_mut(&mut self, id: &u64) -> Option<&mut HeapEntry> {
        self.entries.get_mut(id).map(|slot| &mut slot.entry)
    }

    pub(super) fn insert(&mut self, id: u64, entry: HeapEntry) {
        self.entries.insert(
            id,
            MarkedEntry {
                entry,
                marked: false,
            },
        );
    }

    pub(super) fn mark(&mut self, id: u64) -> Option<&HeapEntry> {
        let slot = self.entries.get_mut(&id)?;
        if slot.marked {
            return None;
        }
        slot.marked = true;
        Some(&slot.entry)
    }

    pub(super) fn is_marked(&self, id: u64) -> bool {
        self.entries.get(&id).is_some_and(|slot| slot.marked)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (u64, &HeapEntry)> {
        self.entries.iter().map(|(id, slot)| (*id, &slot.entry))
    }

    pub(super) fn iter_marked_mut(&mut self) -> impl Iterator<Item = &mut HeapEntry> {
        self.entries
            .values_mut()
            .filter(|slot| slot.marked)
            .map(|slot| &mut slot.entry)
    }

    pub(super) fn reset_marks(&mut self) {
        for slot in self.entries.values_mut() {
            slot.marked = false;
        }
    }

    pub(super) fn sweep(&mut self) {
        self.entries
            .retain(|_, slot| std::mem::replace(&mut slot.marked, false));
    }

    pub(super) fn mark_bytes(&self) -> usize {
        self.entries.len() * MARK_BYTES
    }

    #[cfg(test)]
    pub(super) fn keys(&self) -> impl Iterator<Item = &u64> {
        self.entries.keys()
    }
}

/// Strong edges have separate object and Symbol identities. Symbols are not
/// heap entries: Arc ownership alone cannot implement ephemeron reachability.
/// Only identities used as weak keys need a collection-local mark bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TraceKey {
    Object(u64),
    Symbol(u64),
}

#[derive(Default)]
pub(super) struct GcTrace {
    objects: Vec<u64>,
    weak_objects: Vec<u64>,
    symbols: Vec<(u64, bool)>,
    newly_live_symbols: Vec<u64>,
    work: u64,
    work_limit: Option<u64>,
    exhausted: bool,
    storage_exhausted: bool,
}

impl GcTrace {
    pub(super) fn with_symbols(
        identities: impl Iterator<Item = u64>,
        count: usize,
        edges: usize,
    ) -> Result<Self, super::JsError> {
        let error = || super::JsError::Resource("weak collection GC scratch exhausted".into());
        let mut result = Self::default();
        result
            .symbols
            .try_reserve_exact(count)
            .map_err(|_| error())?;
        result
            .newly_live_symbols
            .try_reserve_exact(count)
            .map_err(|_| error())?;
        result
            .weak_objects
            .try_reserve_exact(edges.saturating_mul(2))
            .map_err(|_| error())?;
        for id in identities {
            if result.symbols.last().is_none_or(|(last, _)| *last != id) {
                result.symbols.push((id, false));
            }
        }
        Ok(result)
    }

    pub(super) fn push(&mut self, id: u64) {
        self.objects.push(id);
    }

    pub(super) fn extend<T: Borrow<u64>>(&mut self, ids: impl IntoIterator<Item = T>) {
        self.objects.extend(ids.into_iter().map(|id| *id.borrow()));
    }

    pub(super) fn value(&mut self, value: &JsValue) {
        match value {
            JsValue::Object(id) => self.push(*id),
            JsValue::Symbol(symbol) => self.symbol(symbol.identity()),
            _ => {}
        }
    }

    /// Ephemeron activations use their own preallocated queue. Ordinary strong
    /// graph traversal keeps the existing collector stack; it cannot consume
    /// the separately admitted weak-entry reserve.
    pub(super) fn weak_value(&mut self, value: &JsValue) {
        if let JsValue::Object(id) = value {
            if self.weak_objects.len() == self.weak_objects.capacity() {
                self.storage_exhausted = true;
            } else {
                self.weak_objects.push(*id);
            }
        } else {
            self.value(value);
        }
    }

    pub(super) fn key(&mut self, key: &JsPropertyKey) {
        if let JsPropertyKey::Symbol(symbol) = key {
            self.symbol(symbol.identity());
        }
    }

    fn symbol(&mut self, id: u64) {
        if self.symbols.is_empty() {
            return;
        }
        if !self.admit_work(u64::from(usize::BITS - self.symbols.len().leading_zeros()) + 1) {
            return;
        }
        if let Ok(index) = self.symbols.binary_search_by_key(&id, |(id, _)| *id)
            && !self.symbols[index].1
        {
            self.symbols[index].1 = true;
            self.newly_live_symbols.push(id);
        }
    }

    pub(super) fn symbol_is_marked(&self, id: u64) -> bool {
        self.symbols
            .binary_search_by_key(&id, |(id, _)| *id)
            .is_ok_and(|index| self.symbols[index].1)
    }

    pub(super) fn pop(&mut self) -> Option<TraceKey> {
        self.objects
            .pop()
            .map(TraceKey::Object)
            .or_else(|| self.weak_objects.pop().map(TraceKey::Object))
            .or_else(|| self.newly_live_symbols.pop().map(TraceKey::Symbol))
    }

    pub(super) fn scratch_bytes(&self) -> usize {
        self.weak_objects.capacity() * std::mem::size_of::<u64>()
            + self.symbols.capacity() * std::mem::size_of::<(u64, bool)>()
            + self.newly_live_symbols.capacity() * std::mem::size_of::<u64>()
    }

    pub(super) fn set_work_limit(&mut self, remaining: u64) {
        self.work_limit = Some(remaining);
    }

    pub(super) fn admit_work(&mut self, units: u64) -> bool {
        if self.exhausted {
            return false;
        }
        self.work = self.work.saturating_add(units);
        self.exhausted = self.work_limit.is_some_and(|limit| self.work > limit);
        !self.exhausted
    }

    pub(super) fn work(&self) -> u64 {
        self.work
    }
    pub(super) fn exhausted(&self) -> bool {
        self.exhausted || self.storage_exhausted
    }
    pub(super) fn storage_exhausted(&self) -> bool {
        self.storage_exhausted
    }
}
