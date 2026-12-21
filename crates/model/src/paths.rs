//! Paths through a tree, each one an item after another path.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Node {
    pub prefix: Option<u32>,
    pub item: u32,
}

impl Node {
    fn key(self) -> u64 {
        let prefix = self.prefix.map_or(0, |prefix| u64::from(prefix) + 1);
        prefix << 32 | u64::from(self.item)
    }
}

/// A hash of `Node::key`, much faster than the standard one, as making views
/// is mostly looking nodes up.
#[derive(Debug, Default, Clone, Copy)]
struct KeyHasher(u64);

impl Hasher for KeyHasher {
    fn write(&mut self, _: &[u8]) {
        unreachable!("keys are u64");
    }

    fn write_u64(&mut self, key: u64) {
        let product = u128::from(key ^ 0x9e37_79b9_7f4a_7c15) * 0xd6e8_feb8_6659_fd93;
        self.0 = (product >> 64) as u64 ^ product as u64;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// Unique paths, each one after its prefix.
#[derive(Debug, Default, Clone)]
pub struct PathTable {
    nodes: Vec<Node>,
    ids: HashMap<u64, u32, BuildHasherDefault<KeyHasher>>,
}

impl PathTable {
    /// The id of the path with `item` after `prefix`, adding it if it is new.
    pub fn intern(&mut self, prefix: Option<u32>, item: u32) -> u32 {
        if let Some(prefix) = prefix {
            assert!((prefix as usize) < self.nodes.len(), "unknown prefix");
        }
        let node = Node { prefix, item };
        *self.ids.entry(node.key()).or_insert_with(|| {
            self.nodes.push(node);
            (self.nodes.len() - 1) as u32
        })
    }

    /// The id of the path with `item` after `prefix`, if it is there.
    pub fn find(&self, prefix: Option<u32>, item: u32) -> Option<u32> {
        self.ids.get(&Node { prefix, item }.key()).copied()
    }

    /// The id of the path with `items`, or `None` without any.
    pub fn intern_path(&mut self, items: impl IntoIterator<Item = u32>) -> Option<u32> {
        items.into_iter().fold(None, |prefix, item| Some(self.intern(prefix, item)))
    }

    pub fn get(&self, id: u32) -> Node {
        self.nodes[id as usize]
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Replace `ids` with those of the prefixes of `id`, shortest first, and
    /// `id` itself.
    pub fn path(&self, id: Option<u32>, ids: &mut Vec<u32>) {
        ids.clear();
        let mut next = id;
        while let Some(id) = next {
            ids.push(id);
            next = self.get(id).prefix;
        }
        ids.reverse();
    }

    /// The paths that lead to `id`, from the first, and `id`.
    pub fn paths(&self, id: u32) -> Vec<u32> {
        let mut ids = Vec::new();
        self.path(Some(id), &mut ids);
        ids
    }

    /// The items of path `id`, in order.
    pub fn items(&self, id: u32) -> Vec<u32> {
        let mut ids = Vec::new();
        self.path(Some(id), &mut ids);
        ids.into_iter().map(|id| self.get(id).item).collect()
    }
}
