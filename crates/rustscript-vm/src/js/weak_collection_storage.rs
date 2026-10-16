//! Identity-only weak keys in a reusable AVL arena. No key owns a guest value.
//! The collector, rather than ordinary tracing, decides which values are live.
use super::*;
use std::cmp::Ordering;

pub(in crate::js::runtime) const GC_SLOT_RESERVE: usize = 64;
pub(in crate::js::runtime) const GC_COLLECTION_RESERVE: usize = 128;
const SLOT_BYTES: usize = std::mem::size_of::<Slot>() + GC_SLOT_RESERVE;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::js::runtime) enum WeakKey {
    Object(u64),
    Symbol(u64),
}

#[derive(Clone, Copy, Debug, Default)]
struct Links {
    left: Option<usize>,
    right: Option<usize>,
    parent: Option<usize>,
    height: u8,
}
#[derive(Clone, Debug)]
struct Entry {
    key: WeakKey,
    value: JsValue,
    links: Links,
}
#[derive(Clone, Debug, Default)]
struct Slot {
    entry: Option<Entry>,
    free: Option<usize>,
}
#[derive(Clone, Debug)]
pub(in crate::js::runtime) struct WeakCollection {
    pub(super) map: bool,
    slots: Vec<Slot>,
    root: Option<usize>,
    free: Option<usize>,
    length: usize,
}
fn payload(value: &JsValue) -> usize {
    value_bytes(value).saturating_sub(std::mem::size_of::<JsValue>())
}
impl WeakCollection {
    pub(super) fn new(map: bool) -> Self {
        Self {
            map,
            slots: Vec::new(),
            root: None,
            free: None,
            length: 0,
        }
    }
    pub(in crate::js::runtime) fn len(&self) -> usize {
        self.length
    }
    pub(in crate::js::runtime) fn iter(&self) -> impl Iterator<Item = (WeakKey, &JsValue)> {
        self.slots
            .iter()
            .filter_map(|slot| slot.entry.as_ref().map(|entry| (entry.key, &entry.value)))
    }
    /// GC-only borrowed lookup. Its caller admits the logarithmic walk before
    /// entering the collector; guest operations meter each comparison instead.
    pub(in crate::js::runtime) fn get(&self, key: WeakKey) -> Option<&JsValue> {
        let mut at = self.root;
        while let Some(i) = at {
            let entry = self.entry(i);
            at = match key.cmp(&entry.key) {
                Ordering::Equal => return Some(&entry.value),
                Ordering::Less => entry.links.left,
                Ordering::Greater => entry.links.right,
            };
        }
        None
    }
    pub(in crate::js::runtime) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + GC_COLLECTION_RESERVE
            + self.slots.capacity() * SLOT_BYTES
            + self.iter().map(|(_, value)| payload(value)).sum::<usize>()
    }
    /// Upper bound for all six arena scans in GC: incidence-index creation,
    /// initial accounting, live-map tracing, before/prune/after accounting.
    /// Empty slots still cost work. Deletion never increases tree height.
    pub(in crate::js::runtime) fn scan_work_bound(&self) -> usize {
        self.slots
            .len()
            .saturating_mul(6)
            .saturating_add(self.length.saturating_mul(self.mutation_work() as usize))
    }
    pub(in crate::js::runtime) fn retain(&mut self, mut keep: impl FnMut(WeakKey) -> bool) {
        for i in 0..self.slots.len() {
            if self.slots[i].entry.as_ref().is_some_and(|e| !keep(e.key)) {
                self.remove(i);
            }
        }
    }
    fn entry(&self, i: usize) -> &Entry {
        self.slots[i]
            .entry
            .as_ref()
            .expect("live weak collection node")
    }
    fn links(&self, i: usize) -> Links {
        self.entry(i).links
    }
    fn links_mut(&mut self, i: usize) -> &mut Links {
        &mut self.slots[i]
            .entry
            .as_mut()
            .expect("live weak collection node")
            .links
    }
    fn height(&self, i: Option<usize>) -> u8 {
        i.map_or(0, |i| self.links(i).height)
    }
    fn update(&mut self, i: usize) {
        let links = self.links(i);
        let height = 1 + self.height(links.left).max(self.height(links.right));
        self.links_mut(i).height = height;
    }
    fn replace(&mut self, old: usize, new: Option<usize>) {
        let parent = self.links(old).parent;
        if let Some(p) = parent {
            if self.links(p).left == Some(old) {
                self.links_mut(p).left = new;
            } else {
                self.links_mut(p).right = new;
            }
        } else {
            self.root = new;
        }
        if let Some(n) = new {
            self.links_mut(n).parent = parent;
        }
    }
    fn rotate(&mut self, x: usize, left: bool) -> usize {
        let y = if left {
            self.links(x).right
        } else {
            self.links(x).left
        }
        .expect("AVL rotation child");
        let middle = if left {
            self.links(y).left
        } else {
            self.links(y).right
        };
        self.replace(x, Some(y));
        if left {
            self.links_mut(y).left = Some(x);
            self.links_mut(x).right = middle;
        } else {
            self.links_mut(y).right = Some(x);
            self.links_mut(x).left = middle;
        }
        self.links_mut(x).parent = Some(y);
        if let Some(m) = middle {
            self.links_mut(m).parent = Some(x);
        }
        self.update(x);
        self.update(y);
        y
    }
    fn balance(&mut self, mut at: Option<usize>) {
        while let Some(i) = at {
            self.update(i);
            let links = self.links(i);
            let delta = i16::from(self.height(links.left)) - i16::from(self.height(links.right));
            let root = if delta > 1 {
                let a = links.left.unwrap();
                let child = self.links(a);
                if self.height(child.left) < self.height(child.right) {
                    self.rotate(a, true);
                }
                self.rotate(i, false)
            } else if delta < -1 {
                let a = links.right.unwrap();
                let child = self.links(a);
                if self.height(child.right) < self.height(child.left) {
                    self.rotate(a, false);
                }
                self.rotate(i, true)
            } else {
                i
            };
            at = self.links(root).parent;
        }
    }
    fn attach(&mut self, i: usize, parent: Option<usize>, left: bool) {
        *self.links_mut(i) = Links {
            parent,
            height: 1,
            ..Links::default()
        };
        if let Some(p) = parent {
            if left {
                self.links_mut(p).left = Some(i);
            } else {
                self.links_mut(p).right = Some(i);
            }
        } else {
            self.root = Some(i);
        }
        self.balance(parent);
    }
    fn remove(&mut self, i: usize) {
        let links = self.links(i);
        if let (Some(left), Some(right)) = (links.left, links.right) {
            let mut successor = right;
            while let Some(left) = self.links(successor).left {
                successor = left;
            }
            let old_parent = self.links(successor).parent.unwrap();
            let start = if old_parent == i {
                Some(successor)
            } else {
                self.replace(successor, self.links(successor).right);
                self.links_mut(successor).right = links.right;
                self.links_mut(right).parent = Some(successor);
                Some(old_parent)
            };
            self.replace(i, Some(successor));
            self.links_mut(successor).left = links.left;
            self.links_mut(left).parent = Some(successor);
            self.update(successor);
            self.balance(start);
        } else {
            self.replace(i, links.left.or(links.right));
            self.balance(links.parent);
        }
        self.slots[i].entry = None;
        self.slots[i].free = self.free;
        self.free = Some(i);
        self.length -= 1;
    }
    fn mutation_work(&self) -> u64 {
        (u64::from(self.height(self.root)) + 2) * 64
    }

    #[cfg(test)]
    pub(super) fn assert_valid(&self) {
        fn walk(
            state: &WeakCollection,
            node: Option<usize>,
            parent: Option<usize>,
            low: Option<WeakKey>,
            high: Option<WeakKey>,
            seen: &mut BTreeSet<usize>,
        ) -> u8 {
            let Some(i) = node else {
                return 0;
            };
            assert!(seen.insert(i), "cycle in weak collection tree");
            let entry = state.entry(i);
            assert_eq!(entry.links.parent, parent);
            assert!(low.is_none_or(|low| low < entry.key));
            assert!(high.is_none_or(|high| entry.key < high));
            let left = walk(state, entry.links.left, Some(i), low, Some(entry.key), seen);
            let right = walk(
                state,
                entry.links.right,
                Some(i),
                Some(entry.key),
                high,
                seen,
            );
            assert!((i16::from(left) - i16::from(right)).abs() <= 1);
            assert_eq!(entry.links.height, 1 + left.max(right));
            entry.links.height
        }
        let mut live = BTreeSet::new();
        walk(self, self.root, None, None, None, &mut live);
        assert_eq!(live.len(), self.length);
        let mut free = BTreeSet::new();
        let mut at = self.free;
        while let Some(i) = at {
            assert!(free.insert(i), "cycle in weak collection free list");
            assert!(self.slots[i].entry.is_none());
            at = self.slots[i].free;
        }
        assert_eq!(live.len() + free.len(), self.slots.len());
        for (i, slot) in self.slots.iter().enumerate() {
            assert_eq!(slot.entry.is_some(), live.contains(&i));
        }
    }
}

impl JsRuntime {
    pub(super) fn weak_collection(&self, id: u64) -> Result<&WeakCollection, Fault> {
        match &self.get_object(id)?.kind {
            ObjectKind::WeakCollection(state) => Ok(state),
            _ => Err(JsException::type_error("incompatible weak collection receiver").into()),
        }
    }
    fn weak_collection_mut(&mut self, id: u64) -> Result<&mut WeakCollection, JsError> {
        match &mut self.get_object_mut(id)?.kind {
            ObjectKind::WeakCollection(state) => Ok(state),
            _ => Err(invalid()),
        }
    }
    pub(in crate::js::runtime) fn weak_search(
        &mut self,
        id: u64,
        key: WeakKey,
    ) -> Result<(Option<usize>, Option<usize>, bool), Fault> {
        let mut at = self.weak_collection(id)?.root;
        let mut parent = None;
        let mut left = false;
        while let Some(i) = at {
            self.charge(1)?;
            let entry = self.weak_collection(id)?.entry(i);
            let order = key.cmp(&entry.key);
            if order == Ordering::Equal {
                return Ok((Some(i), parent, left));
            }
            left = order == Ordering::Less;
            parent = Some(i);
            at = if left {
                entry.links.left
            } else {
                entry.links.right
            };
        }
        Ok((None, parent, left))
    }
    pub(in crate::js::runtime) fn weak_get(
        &mut self,
        id: u64,
        key: WeakKey,
    ) -> Result<JsValue, Fault> {
        let Some(i) = self.weak_search(id, key)?.0 else {
            return Ok(JsValue::Undefined);
        };
        let value = &self.weak_collection(id)?.entry(i).value;
        let bytes = payload(value);
        let work = match value {
            JsValue::HostFunction(name) => name.len() as u64 + 1,
            _ => 1,
        };
        self.charge(work)?;
        self.weak_admit(bytes)?;
        Ok(self.weak_collection(id)?.entry(i).value.clone())
    }
    pub(in crate::js::runtime) fn weak_insert(
        &mut self,
        id: u64,
        key: WeakKey,
        value: JsValue,
    ) -> Result<(), Fault> {
        let (found, parent, left) = self.weak_search(id, key)?;
        if let Some(i) = found {
            if !self.weak_collection(id)?.map {
                return Ok(());
            }
            self.charge(1)?;
            self.weak_admit(payload(&value))?;
            let old = payload(&self.weak_collection(id)?.entry(i).value);
            self.weak_collection_mut(id)?.slots[i]
                .entry
                .as_mut()
                .unwrap()
                .value = value;
            self.stats.owned_heap_bytes = self.stats.owned_heap_bytes.saturating_sub(old);
            return Ok(());
        }
        self.charge(self.weak_collection(id)?.mutation_work())?;
        let (capacity, length, free) = {
            let state = self.weak_collection(id)?;
            (state.slots.capacity(), state.slots.len(), state.free)
        };
        if free.is_none() && length == capacity {
            let next = capacity.max(4).checked_mul(2).ok_or_else(storage)?;
            self.charge(length as u64 + 1)?;
            let bytes = next.checked_mul(SLOT_BYTES).ok_or_else(storage)?;
            let owned = self.stats.owned_heap_bytes;
            let debt = self.bytes_since_collection;
            self.weak_admit(bytes)?;
            if self
                .weak_collection_mut(id)?
                .slots
                .try_reserve_exact(next - length)
                .is_err()
            {
                self.stats.owned_heap_bytes = owned;
                self.bytes_since_collection = debt;
                return Err(storage().into());
            }
            let actual = self.weak_collection(id)?.slots.capacity();
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .saturating_sub(capacity * SLOT_BYTES);
            if actual > next {
                // The allocation is already retained in the arena if its
                // allocator-provided excess crosses the profile's ceiling.
                self.charge_bytes((actual - next) * SLOT_BYTES)?;
            }
        }
        self.weak_admit(payload(&value))?;
        let state = self.weak_collection_mut(id)?;
        let i = if let Some(i) = state.free {
            state.free = state.slots[i].free;
            i
        } else {
            state.slots.push(Slot::default());
            state.slots.len() - 1
        };
        state.slots[i] = Slot {
            entry: Some(Entry {
                key,
                value,
                links: Links::default(),
            }),
            free: None,
        };
        state.length += 1;
        state.attach(i, parent, left);
        Ok(())
    }
    pub(in crate::js::runtime) fn weak_delete(
        &mut self,
        id: u64,
        key: WeakKey,
    ) -> Result<bool, Fault> {
        let Some(i) = self.weak_search(id, key)?.0 else {
            return Ok(false);
        };
        self.charge(self.weak_collection(id)?.mutation_work())?;
        let bytes = payload(&self.weak_collection(id)?.entry(i).value);
        self.weak_collection_mut(id)?.remove(i);
        self.stats.owned_heap_bytes = self.stats.owned_heap_bytes.saturating_sub(bytes);
        Ok(true)
    }
}
