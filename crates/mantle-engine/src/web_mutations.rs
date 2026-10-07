//! Atomic topology changes for variadic DOM insertion APIs. Preflight uses only
//! bounded node-index arrays; node contents and identities are never copied.
use crate::{Document, error::WEB_DEPTH};
use std::collections::HashSet;

impl Document {
    pub fn web_contains(&self, parent: u64, child: u64) -> Result<bool, String> {
        let p = self.web_index(parent)?;
        let mut current = Some(self.web_index(child)?);
        while let Some(i) = current {
            self.charge_web_work(1, 0);
            if self.nodes[i].parser_pending {
                return Ok(false);
            }
            if i == p {
                return Ok(true);
            }
            current = self.nodes[i].parent;
        }
        Ok(false)
    }
    /// Insert before a reference, optionally replacing that reference or all
    /// current children. Future parser nodes remain outside the guest's view.
    pub fn web_insert_many(
        &mut self,
        parent: u64,
        nodes: &[u64],
        before: Option<u64>,
        replace_one: bool,
        replace_all: bool,
    ) -> Result<(), String> {
        let p = self.web_index(parent)?;
        if self.nodes[p].tag == "#text" || self.nodes[p].parser_pending {
            return Err("invalid DOM hierarchy".into());
        }
        let before = before.map(|id| self.web_index(id)).transpose()?;
        if before.is_some_and(|i| self.nodes[i].parent != Some(p) || self.nodes[i].parser_pending)
            || (replace_one && before.is_none())
        {
            return Err("reference node is not a current child".into());
        }
        // Preserve the existing insertion path for JSX builders that append
        // one fresh child, avoiding a whole-tree topology copy on each append.
        if !replace_one && !replace_all && nodes.len() <= 1 {
            let Some(&child) = nodes.first() else {
                return Ok(());
            };
            let c = self.web_index(child)?;
            if p == 0
                && (self.nodes[c].tag.starts_with('#')
                    || self.nodes[p]
                        .children
                        .iter()
                        .any(|&i| i != c && !self.nodes[i].tag.starts_with('#')))
            {
                return Err("document may contain only one element and no text children".into());
            }
            if self.nodes[c].parser_pending {
                return Err("invalid DOM hierarchy".into());
            }
            return self.web_insert(parent, child, before.map(|i| self.id(i)));
        }
        let mut unique = HashSet::new();
        let mut items = vec![];
        for id in nodes.iter().rev() {
            let index = self.web_index(*id)?;
            if index == 0 || self.nodes[index].parser_pending {
                return Err("invalid DOM hierarchy".into());
            }
            if unique.insert(index) {
                items.push(index);
            }
        }
        items.reverse();
        let mut ancestor = Some(p);
        let mut depth = 0;
        while let Some(i) = ancestor {
            self.charge_web_work(1, 0);
            if unique.contains(&i) {
                return Err("DOM insertion would create a cycle".into());
            }
            depth += 1;
            if depth > 128 {
                return Err(WEB_DEPTH.into());
            }
            ancestor = self.nodes[i].parent;
        }
        self.charge_web_work(self.nodes.len() * 2, self.nodes.len() * 24);
        let mut parents: Vec<_> = self.nodes.iter().map(|n| n.parent).collect();
        let mut children: Vec<_> = self.nodes.iter().map(|n| n.children.clone()).collect();
        // Move duplicates once in last-argument order, as conversion through a
        // temporary DocumentFragment would. A moved reference advances to the
        // first following sibling that is not also being moved.
        let reference = before.and_then(|b| {
            let position = children[p].iter().position(|&i| i == b)?;
            children[p][position..]
                .iter()
                .copied()
                .find(|i| !unique.contains(i) && !(replace_one && *i == b))
        });
        let old_parents = items
            .iter()
            .filter_map(|&item| parents[item])
            .collect::<HashSet<_>>();
        for old in old_parents {
            self.charge_web_work(children[old].len(), 0);
            children[old].retain(|i| !unique.contains(i));
        }
        for &item in &items {
            parents[item] = None;
        }
        if replace_all {
            let old = std::mem::take(&mut children[p]);
            for child in old {
                if self.nodes[child].parser_pending {
                    children[p].push(child);
                } else {
                    parents[child] = None;
                }
            }
        } else if replace_one
            && let Some(old) = before
            && !unique.contains(&old)
        {
            children[p].retain(|&i| i != old);
            parents[old] = None;
        }
        let position = if replace_all {
            0
        } else {
            reference
                .and_then(|r| children[p].iter().position(|&i| i == r))
                .unwrap_or_else(|| {
                    children[p]
                        .iter()
                        .position(|&i| self.nodes[i].parser_pending)
                        .unwrap_or(children[p].len())
                })
        };
        children[p].splice(position..position, items.iter().copied());
        for &item in &items {
            parents[item] = Some(p);
        }
        if p == 0
            && (children[p].iter().any(|&i| self.nodes[i].tag == "#text")
                || children[p]
                    .iter()
                    .filter(|&&i| !self.nodes[i].tag.starts_with('#'))
                    .count()
                    > 1)
        {
            return Err("document may contain only one element and no text children".into());
        }
        let mut pending: Vec<_> = items.iter().map(|&i| (i, depth + 1)).collect();
        while let Some((i, d)) = pending.pop() {
            self.charge_web_work(1, 0);
            if d > 128 {
                return Err(WEB_DEPTH.into());
            }
            pending.extend(children[i].iter().map(|&i| (i, d + 1)));
        }
        for (i, (parent, children)) in parents.into_iter().zip(children).enumerate() {
            self.nodes[i].parent = parent;
            self.nodes[i].children = children;
        }
        self.stylesheets_dirty = true;
        self.geometry_snapshot = None;
        Ok(())
    }
}
