//! Immutable lexical private-name tables. Names live once in PrivateName heap
//! entries; each scope stores sorted identities and searches them explicitly.
//! All comparison work is admitted before bounded byte slices are inspected.
use super::*;
use std::cmp::Ordering as CmpOrdering;

#[derive(Clone, Debug, Default)]
pub(super) struct PrivateNames {
    identities: Vec<u64>,
}
impl PrivateNames {
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.identities.capacity() * std::mem::size_of::<u64>()
    }
    pub(super) fn trace(&self, out: &mut Vec<u64>) {
        out.extend(self.identities.iter().copied());
    }
}
#[derive(Clone, Copy)]
enum NameRef<'a> {
    Identity(u64),
    Text(&'a str),
}
fn invalid() -> JsError {
    JsError::Verification("invalid private-name table".into())
}
fn overflow() -> JsError {
    JsError::Resource("private-name storage exhausted".into())
}

impl JsRuntime {
    fn private_text<'a>(&'a self, name: NameRef<'a>) -> Result<&'a str, JsError> {
        match name {
            NameRef::Text(text) => Ok(text),
            NameRef::Identity(id) => match self.heap.get(&id) {
                Some(HeapEntry::PrivateName(text)) => Ok(text),
                _ => Err(invalid()),
            },
        }
    }
    fn compare_private_names(
        &mut self,
        left: NameRef<'_>,
        right: NameRef<'_>,
    ) -> Result<CmpOrdering, JsError> {
        self.charge(1)?;
        if matches!((left, right), (NameRef::Identity(a), NameRef::Identity(b)) if a == b) {
            return Ok(CmpOrdering::Equal);
        }
        let left_len = self.private_text(left)?.len();
        let right_len = self.private_text(right)?.len();
        let common = left_len.min(right_len);
        let mut offset = 0;
        while offset < common {
            let end = (offset + 32).min(common);
            // At most 32 bytes from each name plus one loop visit. A mismatch
            // stops here; unrelated suffixes are neither scanned nor charged.
            self.charge((2 * (end - offset) + 1) as u64)?;
            let order = self.private_text(left)?.as_bytes()[offset..end]
                .cmp(&self.private_text(right)?.as_bytes()[offset..end]);
            if order != CmpOrdering::Equal {
                return Ok(order);
            }
            offset = end;
        }
        self.charge(1)?;
        Ok(left_len.cmp(&right_len))
    }
    fn sift_private_names(
        &mut self,
        ids: &mut [u64],
        mut root: usize,
        end: usize,
    ) -> Result<(), JsError> {
        loop {
            self.charge(1)?;
            let child = root
                .checked_mul(2)
                .and_then(|n| n.checked_add(1))
                .ok_or_else(overflow)?;
            if child >= end {
                return Ok(());
            }
            let mut larger = child;
            if child + 1 < end
                && self.compare_private_names(
                    NameRef::Identity(ids[child]),
                    NameRef::Identity(ids[child + 1]),
                )? == CmpOrdering::Less
            {
                larger += 1;
            }
            if self.compare_private_names(
                NameRef::Identity(ids[root]),
                NameRef::Identity(ids[larger]),
            )? != CmpOrdering::Less
            {
                return Ok(());
            }
            self.charge(1)?;
            ids.swap(root, larger);
            root = larger;
        }
    }
    fn sort_private_names(&mut self, ids: &mut [u64]) -> Result<(), JsError> {
        // Fallible in-place heapsort: no allocation, recursion, callback or
        // unmetered library sort after a fuel failure. Every sift has O(log n)
        // comparisons; construction is O(n log n), lookup O(log n).
        let count = ids.len();
        for root in (0..count / 2).rev() {
            self.sift_private_names(ids, root, count)?;
        }
        for end in (1..count).rev() {
            self.charge(1)?;
            ids.swap(0, end);
            self.sift_private_names(ids, 0, end)?;
        }
        Ok(())
    }
    fn admit_private_scratch(&mut self, bytes: usize, admitted: &mut usize) -> Result<(), JsError> {
        *admitted = admitted.checked_add(bytes).ok_or_else(overflow)?;
        self.charge_bytes(bytes)
    }
    fn release_private_scratch(&mut self, bytes: usize) -> Result<(), JsError> {
        // These tables are built synchronously without collection or guest code;
        // every receipt belongs to the current allocation epoch, even on failure.
        self.stats.owned_heap_bytes = self
            .stats
            .owned_heap_bytes
            .checked_sub(bytes)
            .ok_or_else(invalid)?;
        self.bytes_since_collection = self
            .bytes_since_collection
            .checked_sub(bytes)
            .ok_or_else(invalid)?;
        Ok(())
    }
    fn reserve_private_ids(
        &mut self,
        ids: &mut Vec<u64>,
        additional: usize,
        admitted: &mut usize,
    ) -> Result<(), JsError> {
        let required = ids.len().checked_add(additional).ok_or_else(overflow)?;
        if required <= ids.capacity() {
            return Ok(());
        }
        let required = required.max(ids.capacity().saturating_mul(2));
        self.charge(ids.len() as u64 + 1)?;
        let old_bytes = ids
            .capacity()
            .checked_mul(std::mem::size_of::<u64>())
            .ok_or_else(overflow)?;
        let bytes = required
            .checked_mul(std::mem::size_of::<u64>())
            .ok_or_else(overflow)?;
        self.admit_private_scratch(bytes, admitted)?;
        ids.try_reserve_exact(required - ids.len())
            .map_err(|_| overflow())?;
        let extra = (ids.capacity() - required)
            .checked_mul(std::mem::size_of::<u64>())
            .ok_or_else(overflow)?;
        self.admit_private_scratch(extra, admitted)?;
        self.release_private_scratch(old_bytes)?;
        *admitted = admitted.checked_sub(old_bytes).ok_or_else(invalid)?;
        Ok(())
    }
    pub(super) fn enter_private_scope(&mut self, names: Vec<String>) -> Result<(), Fault> {
        if self.frames.last().ok_or_else(invalid)?.scopes.len() >= 256 {
            return Err(JsError::Resource("lexical scope depth exceeded".into()).into());
        }
        let parent = self.frames.last().ok_or_else(invalid)?.environment;
        let mut ids = Vec::new();
        let mut admitted = 0;
        let result = (|| -> Result<(), JsError> {
            self.reserve_private_ids(&mut ids, names.len(), &mut admitted)?;
            for name in names {
                self.charge(1)?;
                // Move the instruction-owned String; no second key copy remains
                // in the dictionary. allocate admits its actual String capacity.
                ids.push(self.allocate(HeapEntry::PrivateName(name))?);
            }
            self.sort_private_names(&mut ids)?;
            for pair in ids.windows(2) {
                if self
                    .compare_private_names(NameRef::Identity(pair[0]), NameRef::Identity(pair[1]))?
                    == CmpOrdering::Equal
                {
                    return Err(invalid());
                }
            }
            self.admit_private_scratch(std::mem::size_of::<PrivateNames>(), &mut admitted)?;
            let private_names = Box::new(PrivateNames {
                identities: std::mem::take(&mut ids),
            });
            // Transfer the admitted buffer into the heap entry. There is no
            // callback, collection or allocation between receipt handoff and
            // allocate's full entry admission, including this same buffer.
            self.release_private_scratch(admitted)?;
            admitted = 0;
            let environment = self.allocate(HeapEntry::Environment {
                parent: Some(parent),
                bindings: BTreeMap::new(),
                private_names: Some(private_names),
            })?;
            self.charge_bytes(std::mem::size_of::<u64>())?;
            let frame = self.frames.last_mut().ok_or_else(invalid)?;
            frame.scopes.push(parent);
            frame.environment = environment;
            Ok(())
        })();
        self.release_private_scratch(admitted)?;
        result.map_err(Into::into)
    }
    fn scope_private_ids(&self, environment: u64) -> Result<&[u64], JsError> {
        match self.heap.get(&environment) {
            Some(HeapEntry::Environment { private_names, .. }) => Ok(private_names
                .as_ref()
                .map_or(&[], |names| names.identities.as_slice())),
            _ => Err(invalid()),
        }
    }
    pub(super) fn private_name(&mut self, name: &str) -> Result<u64, Fault> {
        let mut current = Some(self.frames.last().ok_or_else(invalid)?.environment);
        while let Some(environment) = current {
            self.charge(1)?;
            let Some(HeapEntry::Environment { parent, .. }) = self.heap.get(&environment) else {
                return Err(invalid().into());
            };
            current = *parent;
            let mut lo = 0;
            let mut hi = self.scope_private_ids(environment)?.len();
            while lo < hi {
                self.charge(1)?;
                let middle = lo + (hi - lo) / 2;
                let id = self.scope_private_ids(environment)?[middle];
                match self.compare_private_names(NameRef::Text(name), NameRef::Identity(id))? {
                    CmpOrdering::Equal => return Ok(id),
                    CmpOrdering::Less => hi = middle,
                    CmpOrdering::Greater => lo = middle + 1,
                }
            }
        }
        Err(JsException::syntax_error("private name is not in scope").into())
    }
    pub(super) fn eval_private_names(
        &mut self,
        mut current: Option<u64>,
    ) -> Result<Vec<String>, JsError> {
        let mut ids = Vec::new();
        let mut admitted = 0;
        let result = (|| -> Result<Vec<String>, JsError> {
            while let Some(environment) = current {
                self.charge(1)?;
                let Some(HeapEntry::Environment { parent, .. }) = self.heap.get(&environment)
                else {
                    return Err(invalid());
                };
                current = *parent;
                let count = self.scope_private_ids(environment)?.len();
                self.charge(count as u64)?;
                self.reserve_private_ids(&mut ids, count, &mut admitted)?;
                ids.extend_from_slice(self.scope_private_ids(environment)?);
            }
            self.sort_private_names(&mut ids)?;
            let mut unique = 0;
            for index in 0..ids.len() {
                self.charge(1)?;
                if unique == 0
                    || self.compare_private_names(
                        NameRef::Identity(ids[unique - 1]),
                        NameRef::Identity(ids[index]),
                    )? != CmpOrdering::Equal
                {
                    ids[unique] = ids[index];
                    unique += 1;
                }
            }
            self.charge_bytes(
                unique
                    .checked_mul(std::mem::size_of::<String>())
                    .ok_or_else(overflow)?,
            )?;
            let mut names = Vec::new();
            names.try_reserve_exact(unique).map_err(|_| overflow())?;
            self.charge_bytes((names.capacity() - unique) * std::mem::size_of::<String>())?;
            for id in ids.iter().take(unique) {
                self.charge(1)?;
                let len = self.private_text(NameRef::Identity(*id))?.len();
                self.charge(len as u64)?;
                self.charge_bytes(len)?;
                let name = self.private_text(NameRef::Identity(*id))?.to_owned();
                self.charge_bytes(name.capacity().saturating_sub(len))?;
                names.push(name);
            }
            Ok(names)
        })();
        self.release_private_scratch(admitted)?;
        result
    }
}

#[cfg(test)]
#[path = "private_names_tests.rs"]
mod tests;
