//! Two AVL indexes over a reusable entry arena. The key index gives logarithmic
//! SameValueZero lookup; the sequence index gives live insertion-order cursors.
//! Empty slots contain no guest payload, and deletion never moves other entries.
use super::*;
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, Default)]
struct Links {
    left: Option<usize>,
    right: Option<usize>,
    parent: Option<usize>,
    height: u8,
}
#[derive(Clone, Debug)]
struct Entry {
    key: JsValue,
    value: JsValue,
    sequence: u64,
    links: [Links; 2],
}
#[derive(Clone, Debug, Default)]
struct Slot {
    entry: Option<Entry>,
    free: Option<usize>,
}
#[derive(Clone, Debug)]
pub(in crate::js::runtime) struct Collection {
    pub(super) map: bool,
    slots: Vec<Slot>,
    roots: [Option<usize>; 2],
    free: Option<usize>,
    pub(super) length: usize,
    sequence: u64,
}
fn payload(value: &JsValue) -> usize {
    value_bytes(value).saturating_sub(std::mem::size_of::<JsValue>())
}
impl Collection {
    pub(super) fn new(map: bool) -> Self {
        Self {
            map,
            slots: Vec::new(),
            roots: [None; 2],
            free: None,
            length: 0,
            sequence: 0,
        }
    }
    pub(in crate::js::runtime) fn trace(&self, pending: &mut Vec<u64>) {
        for entry in self.slots.iter().filter_map(|s| s.entry.as_ref()) {
            for value in [&entry.key, &entry.value] {
                if let JsValue::Object(id) = value {
                    pending.push(*id);
                }
            }
        }
    }
    pub(in crate::js::runtime) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.slots.capacity() * std::mem::size_of::<Slot>()
            + self
                .slots
                .iter()
                .filter_map(|s| s.entry.as_ref())
                .map(|e| payload(&e.key) + payload(&e.value))
                .sum::<usize>()
    }
    fn entry(&self, i: usize) -> &Entry {
        self.slots[i].entry.as_ref().expect("live collection node")
    }
    fn links(&self, i: usize, t: usize) -> Links {
        self.entry(i).links[t]
    }
    fn link_mut(&mut self, i: usize, t: usize) -> &mut Links {
        &mut self.slots[i]
            .entry
            .as_mut()
            .expect("live collection node")
            .links[t]
    }
    fn height(&self, i: Option<usize>, t: usize) -> u8 {
        i.map_or(0, |i| self.links(i, t).height)
    }
    fn update(&mut self, i: usize, t: usize) {
        let l = self.links(i, t);
        let h = 1 + self.height(l.left, t).max(self.height(l.right, t));
        self.link_mut(i, t).height = h;
    }
    fn replace(&mut self, old: usize, new: Option<usize>, t: usize) {
        let parent = self.links(old, t).parent;
        if let Some(p) = parent {
            if self.links(p, t).left == Some(old) {
                self.link_mut(p, t).left = new;
            } else {
                self.link_mut(p, t).right = new;
            }
        } else {
            self.roots[t] = new;
        }
        if let Some(n) = new {
            self.link_mut(n, t).parent = parent;
        }
    }
    fn rotate(&mut self, x: usize, t: usize, left: bool) -> usize {
        let y = if left {
            self.links(x, t).right
        } else {
            self.links(x, t).left
        }
        .expect("AVL rotation child");
        let middle = if left {
            self.links(y, t).left
        } else {
            self.links(y, t).right
        };
        self.replace(x, Some(y), t);
        if left {
            self.link_mut(y, t).left = Some(x);
            self.link_mut(x, t).right = middle;
        } else {
            self.link_mut(y, t).right = Some(x);
            self.link_mut(x, t).left = middle;
        }
        self.link_mut(x, t).parent = Some(y);
        if let Some(m) = middle {
            self.link_mut(m, t).parent = Some(x);
        }
        self.update(x, t);
        self.update(y, t);
        y
    }
    fn balance(&mut self, mut at: Option<usize>, t: usize) {
        while let Some(i) = at {
            self.update(i, t);
            let l = self.links(i, t);
            let delta = i16::from(self.height(l.left, t)) - i16::from(self.height(l.right, t));
            let root = if delta > 1 {
                let a = l.left.unwrap();
                let al = self.links(a, t);
                if self.height(al.left, t) < self.height(al.right, t) {
                    self.rotate(a, t, true);
                }
                self.rotate(i, t, false)
            } else if delta < -1 {
                let a = l.right.unwrap();
                let al = self.links(a, t);
                if self.height(al.right, t) < self.height(al.left, t) {
                    self.rotate(a, t, false);
                }
                self.rotate(i, t, true)
            } else {
                i
            };
            at = self.links(root, t).parent;
        }
    }
    fn attach(&mut self, i: usize, parent: Option<usize>, left: bool, t: usize) {
        *self.link_mut(i, t) = Links {
            parent,
            height: 1,
            ..Links::default()
        };
        if let Some(p) = parent {
            if left {
                self.link_mut(p, t).left = Some(i);
            } else {
                self.link_mut(p, t).right = Some(i);
            }
        } else {
            self.roots[t] = Some(i);
        }
        self.balance(parent, t);
    }
    fn remove_index(&mut self, i: usize, t: usize) {
        let links = self.links(i, t);
        if links.left.is_none() || links.right.is_none() {
            self.replace(i, links.left.or(links.right), t);
            self.balance(links.parent, t);
            return;
        }
        let mut successor = links.right.unwrap();
        while let Some(left) = self.links(successor, t).left {
            successor = left;
        }
        let old_parent = self.links(successor, t).parent.unwrap();
        let start = if old_parent == i {
            Some(successor)
        } else {
            self.replace(successor, self.links(successor, t).right, t);
            self.link_mut(successor, t).right = links.right;
            self.link_mut(links.right.unwrap(), t).parent = Some(successor);
            Some(old_parent)
        };
        self.replace(i, Some(successor), t);
        self.link_mut(successor, t).left = links.left;
        self.link_mut(links.left.unwrap(), t).parent = Some(successor);
        self.update(successor, t);
        self.balance(start, t);
    }
    fn mutation_work(&self) -> u64 {
        (u64::from(self.height(self.roots[0], 0)) + u64::from(self.height(self.roots[1], 1)) + 2)
            * 64
    }
}

fn rank(value: &JsValue) -> u8 {
    match value {
        JsValue::Undefined => 0,
        JsValue::Null => 1,
        JsValue::Boolean(_) => 2,
        JsValue::Number(_) => 3,
        JsValue::BigInt(_) => 4,
        JsValue::String(_) => 5,
        JsValue::Symbol(_) => 6,
        JsValue::Object(_) => 7,
        JsValue::HostObject(_) => 8,
        JsValue::HostFunction(_) => 9,
    }
}
fn canonical(value: JsValue) -> JsValue {
    match value {
        // Float patterns compare numerically: this also canonicalizes -0.
        JsValue::Number(0.0) => JsValue::Number(0.0),
        JsValue::Number(n) if n.is_nan() => JsValue::Number(f64::NAN),
        other => other,
    }
}
impl JsRuntime {
    pub(super) fn collection(&self, id: u64) -> Result<&Collection, Fault> {
        match &self.get_object(id)?.kind {
            ObjectKind::Collection(c) => Ok(c),
            _ => Err(JsException::type_error("incompatible collection receiver").into()),
        }
    }
    fn collection_mut(&mut self, id: u64) -> Result<&mut Collection, JsError> {
        match &mut self.get_object_mut(id)?.kind {
            ObjectKind::Collection(c) => Ok(c),
            _ => Err(JsError::Internal("lost collection brand".into())),
        }
    }
    fn collection_compare(
        &mut self,
        id: u64,
        index: usize,
        key: &JsValue,
    ) -> Result<Ordering, Fault> {
        self.charge(1)?;
        let other = &self.collection(id)?.entry(index).key;
        let r = rank(key).cmp(&rank(other));
        if r != Ordering::Equal {
            return Ok(r);
        }
        if let (JsValue::BigInt(a), JsValue::BigInt(b)) = (key, other) {
            if a.negative() != b.negative() {
                return Ok(b.negative().cmp(&a.negative()));
            }
            if a.same_allocation(b) {
                return Ok(Ordering::Equal);
            }
            let negative = a.negative();
            let length = a.limb_len();
            let order = length.cmp(&b.limb_len());
            if order != Ordering::Equal {
                return Ok(if negative { order.reverse() } else { order });
            }
            // Same-width magnitudes compare most-significant limbs first.
            // Bound every native scan and admit its work before reading limbs.
            let mut remaining = length;
            while remaining != 0 {
                let start = remaining.saturating_sub(32);
                self.charge((remaining - start) as u64)?;
                let JsValue::BigInt(b) = &self.collection(id)?.entry(index).key else {
                    unreachable!()
                };
                for limb in (start..remaining).rev() {
                    let order = a.limb(limb).cmp(&b.limb(limb));
                    if order != Ordering::Equal {
                        return Ok(if negative { order.reverse() } else { order });
                    }
                }
                remaining = start;
            }
            return Ok(Ordering::Equal);
        }
        let scalar = match (key, other) {
            (JsValue::Boolean(a), JsValue::Boolean(b)) => Some(a.cmp(b)),
            (JsValue::Number(a), JsValue::Number(b)) => Some(if a.is_nan() {
                if b.is_nan() {
                    Ordering::Equal
                } else {
                    Ordering::Greater
                }
            } else if b.is_nan() {
                Ordering::Less
            } else if *a == *b {
                Ordering::Equal
            } else {
                a.total_cmp(b)
            }),
            (JsValue::Symbol(a), JsValue::Symbol(b)) => Some(a.cmp(b)),
            (JsValue::Object(a), JsValue::Object(b))
            | (JsValue::HostObject(a), JsValue::HostObject(b)) => Some(a.cmp(b)),
            (JsValue::String(a), JsValue::String(b)) if Arc::ptr_eq(a, b) => Some(Ordering::Equal),
            (JsValue::String(_), JsValue::String(_))
            | (JsValue::HostFunction(_), JsValue::HostFunction(_)) => None,
            _ => Some(Ordering::Equal),
        };
        if let Some(order) = scalar {
            return Ok(order);
        }
        let (a_len, b_len) = match (key, other) {
            (JsValue::String(a), JsValue::String(b)) => (a.len(), b.len()),
            (JsValue::HostFunction(a), JsValue::HostFunction(b)) => (a.len(), b.len()),
            _ => unreachable!(),
        };
        for start in (0..a_len.min(b_len)).step_by(32) {
            let end = (start + 32).min(a_len.min(b_len));
            self.charge((end - start) as u64)?;
            let other = &self.collection(id)?.entry(index).key;
            let order = match (key, other) {
                (JsValue::String(a), JsValue::String(b)) => a[start..end].cmp(&b[start..end]),
                (JsValue::HostFunction(a), JsValue::HostFunction(b)) => {
                    a.as_bytes()[start..end].cmp(&b.as_bytes()[start..end])
                }
                _ => unreachable!(),
            };
            if order != Ordering::Equal {
                return Ok(order);
            }
        }
        Ok(a_len.cmp(&b_len))
    }
    fn collection_search(
        &mut self,
        id: u64,
        key: &JsValue,
    ) -> Result<(Option<usize>, Option<usize>, bool), Fault> {
        let mut at = self.collection(id)?.roots[0];
        let mut parent = None;
        let mut left = false;
        while let Some(i) = at {
            let order = self.collection_compare(id, i, key)?;
            if order == Ordering::Equal {
                return Ok((Some(i), parent, left));
            }
            left = order == Ordering::Less;
            parent = Some(i);
            let l = self.collection(id)?.links(i, 0);
            at = if left { l.left } else { l.right };
        }
        Ok((None, parent, left))
    }
    pub(super) fn collection_has(&mut self, id: u64, key: &JsValue) -> Result<bool, Fault> {
        Ok(self.collection_search(id, key)?.0.is_some())
    }
    pub(super) fn collection_get(&mut self, id: u64, key: &JsValue) -> Result<JsValue, Fault> {
        let Some(i) = self.collection_search(id, key)?.0 else {
            return Ok(JsValue::Undefined);
        };
        self.collection_value(id, i, false)
    }
    pub(super) fn collection_value(
        &mut self,
        id: u64,
        index: usize,
        key: bool,
    ) -> Result<JsValue, Fault> {
        let entry = self.collection(id)?.entry(index);
        let value = if key { &entry.key } else { &entry.value };
        let bytes = payload(value);
        let work = match value {
            JsValue::HostFunction(name) => name.len() as u64 + 1,
            _ => 1,
        };
        self.charge(work)?;
        self.collection_admit_bytes(bytes)?;
        let entry = self.collection(id)?.entry(index);
        Ok(if key {
            entry.key.clone()
        } else {
            entry.value.clone()
        })
    }
    pub(super) fn collection_insert(
        &mut self,
        id: u64,
        key: JsValue,
        value: JsValue,
    ) -> Result<(), Fault> {
        let key = canonical(key);
        let (found, parent, left) = self.collection_search(id, &key)?;
        if let Some(i) = found {
            if !self.collection(id)?.map {
                return Ok(());
            }
            self.charge(1)?;
            self.collection_admit_bytes(payload(&value))?;
            let old = payload(&self.collection(id)?.entry(i).value);
            self.collection_mut(id)?.slots[i]
                .entry
                .as_mut()
                .unwrap()
                .value = value;
            self.stats.owned_heap_bytes = self.stats.owned_heap_bytes.saturating_sub(old);
            return Ok(());
        }
        let sequence = self
            .collection(id)?
            .sequence
            .checked_add(1)
            .ok_or_else(|| JsError::Resource("collection insertion identity exhausted".into()))?;
        let work = self.collection(id)?.mutation_work();
        self.charge(work)?;
        let (capacity, length, free) = {
            let c = self.collection(id)?;
            (c.slots.capacity(), c.slots.len(), c.free)
        };
        if free.is_none() && length == capacity {
            let next = capacity
                .max(4)
                .checked_mul(2)
                .ok_or_else(|| JsError::Resource("collection storage overflow".into()))?;
            self.charge(length as u64 + 1)?;
            let bytes = next
                .checked_mul(std::mem::size_of::<Slot>())
                .ok_or_else(|| JsError::Resource("collection storage overflow".into()))?;
            let owned = self.stats.owned_heap_bytes;
            let debt = self.bytes_since_collection;
            if let Err(e) = self.charge_bytes(bytes) {
                self.stats.owned_heap_bytes = owned;
                self.bytes_since_collection = debt;
                return Err(e.into());
            }
            if self
                .collection_mut(id)?
                .slots
                .try_reserve_exact(next - length)
                .is_err()
            {
                self.stats.owned_heap_bytes = owned;
                self.bytes_since_collection = debt;
                return Err(
                    JsError::Resource("collection storage allocation failed".into()).into(),
                );
            }
            let actual = self.collection(id)?.slots.capacity();
            if actual > next {
                self.charge_bytes((actual - next) * std::mem::size_of::<Slot>())?;
            }
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .saturating_sub(capacity * std::mem::size_of::<Slot>());
        }
        self.collection_admit_bytes(payload(&key) + payload(&value))?;
        let c = self.collection_mut(id)?;
        let i = if let Some(i) = c.free {
            c.free = c.slots[i].free;
            i
        } else {
            c.slots.push(Slot::default());
            c.slots.len() - 1
        };
        c.slots[i] = Slot {
            entry: Some(Entry {
                key,
                value,
                sequence,
                links: [Links::default(); 2],
            }),
            free: None,
        };
        c.sequence = sequence;
        c.length += 1;
        c.attach(i, parent, left, 0);
        let mut tail = c.roots[1];
        let mut last = None;
        while let Some(i) = tail {
            last = Some(i);
            tail = c.links(i, 1).right;
        }
        c.attach(i, last, false, 1);
        Ok(())
    }
    pub(super) fn collection_delete(&mut self, id: u64, key: &JsValue) -> Result<bool, Fault> {
        let Some(i) = self.collection_search(id, key)?.0 else {
            return Ok(false);
        };
        self.collection_delete_slot(id, i)?;
        Ok(true)
    }
    pub(super) fn collection_delete_slot(&mut self, id: u64, i: usize) -> Result<(), Fault> {
        self.charge(self.collection(id)?.mutation_work())?;
        let c = self.collection_mut(id)?;
        c.remove_index(i, 0);
        c.remove_index(i, 1);
        let entry = c.slots[i].entry.take().unwrap();
        let bytes = payload(&entry.key) + payload(&entry.value);
        c.slots[i].free = c.free;
        c.free = Some(i);
        c.length -= 1;
        self.stats.owned_heap_bytes = self.stats.owned_heap_bytes.saturating_sub(bytes);
        Ok(())
    }
    pub(super) fn collection_after(
        &mut self,
        id: u64,
        after: u64,
    ) -> Result<Option<(usize, u64)>, Fault> {
        let mut at = self.collection(id)?.roots[1];
        let mut result = None;
        while let Some(i) = at {
            self.charge(1)?;
            let e = self.collection(id)?.entry(i);
            if e.sequence > after {
                result = Some((i, e.sequence));
                at = e.links[1].left;
            } else {
                at = e.links[1].right;
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
impl Collection {
    pub(super) fn assert_invariants(&self) {
        fn walk(
            c: &Collection,
            node: Option<usize>,
            parent: Option<usize>,
            tree: usize,
            seen: &mut BTreeSet<usize>,
        ) -> u8 {
            let Some(i) = node else {
                return 0;
            };
            assert!(seen.insert(i), "collection tree contains a cycle");
            let links = c.links(i, tree);
            assert_eq!(links.parent, parent);
            let left = walk(c, links.left, Some(i), tree, seen);
            let right = walk(c, links.right, Some(i), tree, seen);
            assert!(
                (i16::from(left) - i16::from(right)).abs() <= 1,
                "unbalanced collection index"
            );
            assert_eq!(links.height, 1 + left.max(right));
            links.height
        }
        for tree in 0..2 {
            let mut seen = BTreeSet::new();
            walk(self, self.roots[tree], None, tree, &mut seen);
            assert_eq!(seen.len(), self.length);
            assert_eq!(
                seen,
                self.slots
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| s.entry.as_ref().map(|_| i))
                    .collect()
            );
        }
        let mut free = self.free;
        let mut seen = BTreeSet::new();
        while let Some(i) = free {
            assert!(seen.insert(i));
            assert!(self.slots[i].entry.is_none());
            free = self.slots[i].free;
        }
        assert_eq!(seen.len() + self.length, self.slots.len());
    }
}
