//! Heap-local mark bits avoid a second lookup table during collection. Object
//! handles remain sparse realm identities; scratch space never follows the
//! largest historical handle. Sweep resets marks before the next collection.
use super::HeapEntry;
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
