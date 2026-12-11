//! Compact arena-backed JSON document.
//!
//! Nodes are packed into 20 bytes each (`Copy`, zero heap allocations).
//! Leaf nodes and empty containers take zero extra metadata. Non-empty
//! containers store a 16-byte `ContainerMeta` and share a flat `child_pool`
//! slice (falling back to `edited_children` only for containers mutated after
//! load). The string pool packs ordinary strings together, takes ownership of
//! large parser buffers, and releases its intern hash table after loading.

use std::collections::HashMap;
use std::io::{self, Write};

pub type NodeId = u32;
pub type StrId = u32;
pub const NIL: NodeId = u32::MAX;

const FLAG_KIND_MASK: u8 = 0b0000_0111;
const FLAG_DELETED: u8 = 0b0000_1000;
const FLAG_COLLAPSED: u8 = 0b0001_0000;
const FLAG_BOOL: u8 = 0b0010_0000;

const MAX_INTERN_LEN: usize = 256;
const LAZY_REBUILD_MAX_STRINGS: usize = 250_000;
const OWNED_TOKEN_MIN_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Null = 0,
    Bool = 1,
    Number = 2,
    String = 3,
    Array = 4,
    Object = 5,
}

impl Kind {
    #[inline]
    pub fn is_container(self) -> bool {
        matches!(self, Kind::Array | Kind::Object)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Null => "null",
            Kind::Bool => "bool",
            Kind::Number => "number",
            Kind::String => "string",
            Kind::Array => "array",
            Kind::Object => "object",
        }
    }

    pub fn all() -> [Kind; 6] {
        [
            Kind::Null,
            Kind::Bool,
            Kind::Number,
            Kind::String,
            Kind::Array,
            Kind::Object,
        ]
    }

    #[inline]
    fn from_u8(v: u8) -> Self {
        match v {
            0 => Kind::Null,
            1 => Kind::Bool,
            2 => Kind::Number,
            3 => Kind::String,
            4 => Kind::Array,
            _ => Kind::Object,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Json,
    JsonLines,
}

impl SourceKind {
    pub fn label(self) -> &'static str {
        match self {
            SourceKind::Json => "JSON",
            SourceKind::JsonLines => "JSONL",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub nulls: u64,
    pub bools: u64,
    pub numbers: u64,
    pub strings: u64,
    pub arrays: u64,
    pub objects: u64,
}

impl Counts {
    fn bump(&mut self, kind: Kind, delta: i64) {
        let slot = match kind {
            Kind::Null => &mut self.nulls,
            Kind::Bool => &mut self.bools,
            Kind::Number => &mut self.numbers,
            Kind::String => &mut self.strings,
            Kind::Array => &mut self.arrays,
            Kind::Object => &mut self.objects,
        };
        if delta >= 0 {
            *slot = slot.saturating_add(delta as u64);
        } else {
            *slot = slot.saturating_sub((-delta) as u64);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub parent: NodeId,
    pub child_index: u32,
    key: u32,     // NIL = None
    payload: u32, // StrId for String/Number, ContainerId for Array/Object (NIL if empty)
    flags: u8,
}

impl Node {
    #[inline]
    pub fn kind(self) -> Kind {
        Kind::from_u8(self.flags & FLAG_KIND_MASK)
    }

    #[inline]
    fn set_kind(&mut self, kind: Kind) {
        self.flags = (self.flags & !FLAG_KIND_MASK) | (kind as u8);
    }

    #[inline]
    pub fn is_deleted(self) -> bool {
        (self.flags & FLAG_DELETED) != 0
    }

    #[inline]
    fn set_deleted(&mut self, deleted: bool) {
        if deleted {
            self.flags |= FLAG_DELETED;
        } else {
            self.flags &= !FLAG_DELETED;
        }
    }

    #[inline]
    pub fn is_collapsed(self) -> bool {
        (self.flags & FLAG_COLLAPSED) != 0
    }

    #[inline]
    pub fn set_collapsed(&mut self, collapsed: bool) {
        if collapsed {
            self.flags |= FLAG_COLLAPSED;
        } else {
            self.flags &= !FLAG_COLLAPSED;
        }
    }

    #[inline]
    pub fn bool_value(self) -> bool {
        (self.flags & FLAG_BOOL) != 0
    }

    #[inline]
    pub fn set_bool_value(&mut self, v: bool) {
        if v {
            self.flags |= FLAG_BOOL;
        } else {
            self.flags &= !FLAG_BOOL;
        }
    }

    #[inline]
    pub fn key(self) -> Option<StrId> {
        if self.key == NIL {
            None
        } else {
            Some(self.key)
        }
    }

    #[inline]
    pub fn value(self) -> Option<StrId> {
        if matches!(self.kind(), Kind::String | Kind::Number) && self.payload != NIL {
            Some(self.payload)
        } else {
            None
        }
    }

    #[inline]
    fn meta_id(self) -> Option<u32> {
        if self.kind().is_container() && self.payload != NIL {
            Some(self.payload)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ContainerMeta {
    visible_rows: u32,
    uniform_vr: u32, // NIL = non-uniform (None)
    start: u32,
    len: u32,
}

#[derive(Default)]
struct StringPool {
    data: Vec<u8>,
    ends: Vec<u32>,
    // Large strings have empty spans in `data`. Keep these entries sorted by ID.
    large: Vec<(StrId, String)>,
}

impl StringPool {
    #[inline]
    fn len(&self) -> usize {
        self.ends.len()
    }

    #[inline]
    fn get(&self, id: StrId) -> &str {
        let idx = id as usize;
        let Some(&end) = self.ends.get(idx) else {
            return "";
        };
        let start = if idx == 0 {
            0
        } else {
            self.ends[idx - 1] as usize
        };
        if start == end as usize {
            return self
                .large
                .binary_search_by_key(&id, |&(stored, _)| stored)
                .map_or("", |i| self.large[i].1.as_str());
        }
        // SAFETY: only valid UTF-8 strings are pushed into `data`.
        unsafe { std::str::from_utf8_unchecked(&self.data[start..end as usize]) }
    }

    fn push(&mut self, s: &str) -> StrId {
        let id = self.ends.len() as StrId;
        assert!(id != u32::MAX, "字符串数量超出 u32 上限");
        let new_end = self
            .data
            .len()
            .checked_add(s.len())
            .and_then(|v| u32::try_from(v).ok())
            .expect("字符串总字节数超出 4 GB 上限");
        self.data.extend_from_slice(s.as_bytes());
        self.ends.push(new_end);
        id
    }

    fn push_large(&mut self, s: String) -> StrId {
        let id = self.ends.len() as StrId;
        assert!(id != u32::MAX, "字符串数量超出 u32 上限");
        self.ends.push(self.ends.last().copied().unwrap_or(0));
        self.large.push((id, s));
        id
    }

    fn truncate(&mut self, count: usize) {
        self.ends.truncate(count);
        let new_len = self.ends.last().copied().unwrap_or(0) as usize;
        self.data.truncate(new_len);
        let keep = self.large.partition_point(|&(id, _)| (id as usize) < count);
        self.large.truncate(keep);
    }

    fn shrink_to_fit(&mut self) {
        self.data.shrink_to_fit();
        self.ends.shrink_to_fit();
        self.large.shrink_to_fit();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValueSnap {
    pub kind: Kind,
    pub payload: u32,
    pub bool_value: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum Edit {
    SetValue {
        id: NodeId,
        after: ValueSnap,
    },
    SetKey {
        id: NodeId,
        after: Option<StrId>,
    },
    Attach {
        parent: NodeId,
        index: u32,
        child: NodeId,
    },
    Detach {
        parent: NodeId,
        index: u32,
        child: NodeId,
    },
    SetRoot {
        current: NodeId,
    },
}

#[derive(Clone, Debug)]
pub struct Transaction {
    pub label: &'static str,
    pub ops: Vec<Edit>,
}

#[derive(Clone, Copy, Debug)]
pub struct Located {
    pub id: NodeId,
    pub depth: u32,
    pub closing: bool,
}

pub struct SearchJob {
    pub needle: String,
    pub case_sensitive: bool,
    pub ascii_fold: bool,
    pub keys: bool,
    pub values: bool,
    pub next: usize,
    pub hits: Vec<NodeId>,
    pub done: bool,
    pub capped: bool,
    pub generation: u64,
    needle_lower: String,
}

impl SearchJob {
    pub fn new(query: &str, case_sensitive: bool, keys: bool, values: bool, generation: u64) -> Self {
        let needle = query.to_string();
        let ascii_fold = !case_sensitive && needle.is_ascii();
        let needle_lower = if case_sensitive {
            String::new()
        } else {
            needle.to_lowercase()
        };
        let done = needle.is_empty();
        Self {
            needle,
            case_sensitive,
            ascii_fold,
            keys,
            values,
            next: 0,
            hits: Vec::new(),
            done,
            capped: false,
            generation,
            needle_lower,
        }
    }
}

pub(crate) struct Checkpoint {
    nodes: usize,
    containers: usize,
    child_pool: usize,
    strings: usize,
    live_nodes: u64,
    counts: Counts,
    max_depth: u32,
    warnings: usize,
    duplicate_keys: u64,
    lone_surrogates: u64,
    has_non_ascii: bool,
}

pub struct Document {
    pub(crate) nodes: Vec<Node>,
    containers: Vec<ContainerMeta>,
    child_pool: Vec<NodeId>,
    edited_children: HashMap<u32, Vec<NodeId>>,
    strings: StringPool,
    intern_slots: Vec<StrId>,
    intern_count: usize,
    prefixes: HashMap<NodeId, Vec<u32>>,
    pub root: NodeId,
    pub live_nodes: u64,
    pub max_depth: u32,
    pub counts: Counts,
    pub generation: u64,
    pub source: SourceKind,
    pub warnings: Vec<String>,
    pub duplicate_keys: u64,
    pub lone_surrogates: u64,
    pub has_non_ascii: bool,
}

impl Document {
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            containers: Vec::new(),
            child_pool: Vec::new(),
            edited_children: HashMap::new(),
            strings: StringPool::default(),
            intern_slots: Vec::new(),
            intern_count: 0,
            prefixes: HashMap::new(),
            root: NIL,
            live_nodes: 0,
            max_depth: 0,
            counts: Counts::default(),
            generation: 0,
            source: SourceKind::Json,
            warnings: Vec::new(),
            duplicate_keys: 0,
            lone_surrogates: 0,
            has_non_ascii: false,
        }
    }

    #[inline]
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id as usize).filter(|n| !n.is_deleted())
    }

    #[inline]
    pub fn str(&self, id: StrId) -> &str {
        self.strings.get(id)
    }

    #[inline]
    pub fn key_str(&self, id: NodeId) -> Option<&str> {
        self.nodes.get(id as usize)?.key().map(|k| self.str(k))
    }

    #[inline]
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        let Some(node) = self.nodes.get(id as usize) else {
            return &[];
        };
        let Some(mid) = node.meta_id() else {
            return &[];
        };
        if !self.edited_children.is_empty() {
            if let Some(edited) = self.edited_children.get(&mid) {
                return edited.as_slice();
            }
        }
        let meta = &self.containers[mid as usize];
        let start = meta.start as usize;
        let end = start + meta.len as usize;
        &self.child_pool[start..end]
    }

    #[inline]
    pub fn child_count(&self, id: NodeId) -> usize {
        self.children(id).len()
    }

    #[inline]
    pub fn node_visible_rows(&self, id: NodeId) -> u64 {
        let Some(node) = self.nodes.get(id as usize) else {
            return 0;
        };
        if node.is_deleted() {
            return 0;
        }
        if let Some(mid) = node.meta_id() {
            self.containers[mid as usize].visible_rows as u64
        } else {
            1
        }
    }

    #[inline]
    pub fn visible_rows(&self) -> u64 {
        if self.root == NIL {
            0
        } else {
            self.node_visible_rows(self.root)
        }
    }

    #[inline]
    pub fn is_expanded(&self, id: NodeId) -> bool {
        let Some(n) = self.nodes.get(id as usize) else {
            return false;
        };
        n.kind().is_container() && !n.is_collapsed() && !n.is_deleted() && !self.children(id).is_empty()
    }

    pub(crate) fn intern(&mut self, s: &str) -> StrId {
        if !self.has_non_ascii && s.bytes().any(|b| b >= 0x80) {
            self.has_non_ascii = true;
        }
        if s.len() > MAX_INTERN_LEN {
            return self.strings.push(s);
        }
        if self.intern_slots.is_empty() && self.strings.len() > 0 {
            if self.strings.len() <= LAZY_REBUILD_MAX_STRINGS {
                self.rebuild_intern_table();
            } else {
                return self.strings.push(s);
            }
        }
        self.intern_short(s)
    }

    #[inline]
    pub(crate) fn intern_owned(&mut self, s: String) -> StrId {
        self.intern(&s)
    }

    pub(crate) fn intern_buffer(&mut self, buffer: &mut String) -> StrId {
        if buffer.len() < OWNED_TOKEN_MIN_BYTES {
            return self.intern(buffer);
        }
        self.has_non_ascii = self.has_non_ascii || !buffer.is_ascii();
        self.strings.push_large(std::mem::take(buffer))
    }

    fn intern_short(&mut self, s: &str) -> StrId {
        let h = hash_str(s);
        if self.intern_slots.is_empty() {
            self.resize_intern_table(64);
        } else if (self.intern_count + 1) * 10 >= self.intern_slots.len() * 7 {
            self.resize_intern_table(self.intern_slots.len() * 2);
        }
        let mask = self.intern_slots.len() - 1;
        let mut idx = (h as usize) & mask;
        loop {
            let slot = self.intern_slots[idx];
            if slot == NIL {
                let id = self.strings.push(s);
                self.intern_slots[idx] = id;
                self.intern_count += 1;
                return id;
            }
            if self.strings.get(slot) == s {
                return slot;
            }
            idx = (idx + 1) & mask;
        }
    }

    fn rebuild_intern_table(&mut self) {
        let n = self.strings.len();
        let cap = (n * 2).next_power_of_two().max(64);
        self.intern_slots = vec![NIL; cap];
        self.intern_count = 0;
        let mask = cap - 1;
        for id in 0..n as StrId {
            let s = self.strings.get(id);
            if s.len() > MAX_INTERN_LEN {
                continue;
            }
            let h = hash_str(s);
            let mut idx = (h as usize) & mask;
            loop {
                if self.intern_slots[idx] == NIL {
                    self.intern_slots[idx] = id;
                    self.intern_count += 1;
                    break;
                }
                idx = (idx + 1) & mask;
            }
        }
    }

    fn resize_intern_table(&mut self, new_cap: usize) {
        let cap = new_cap.next_power_of_two().max(64);
        let mut slots = vec![NIL; cap];
        let mask = cap - 1;
        for &id in &self.intern_slots {
            if id == NIL {
                continue;
            }
            let h = hash_str(self.strings.get(id));
            let mut idx = (h as usize) & mask;
            while slots[idx] != NIL {
                idx = (idx + 1) & mask;
            }
            slots[idx] = id;
        }
        self.intern_slots = slots;
    }

    pub(crate) fn alloc(&mut self, kind: Kind, parent: NodeId, key: Option<StrId>) -> NodeId {
        let id = self.nodes.len() as u32;
        assert!(id != u32::MAX, "节点数量超出 u32 上限");
        let mut flags = kind as u8;
        if kind.is_container() {
            flags |= FLAG_COLLAPSED;
        }
        self.nodes.push(Node {
            parent,
            child_index: 0,
            key: key.unwrap_or(NIL),
            payload: NIL,
            flags,
        });
        self.live_nodes += 1;
        self.counts.bump(kind, 1);
        id
    }

    #[inline]
    pub(crate) fn set_bool_value(&mut self, id: NodeId, v: bool) {
        self.nodes[id as usize].set_bool_value(v);
    }

    #[inline]
    pub(crate) fn set_value_id(&mut self, id: NodeId, value: StrId) {
        self.nodes[id as usize].payload = value;
    }

    /// Finalize a parsed container's children in one contiguous slice of `child_pool`.
    pub(crate) fn set_parsed_children(&mut self, parent: NodeId, children: &[NodeId]) {
        if children.is_empty() {
            return;
        }
        let start = self.child_pool.len() as u32;
        let len = children.len() as u32;
        self.child_pool.extend_from_slice(children);
        for (i, &c) in children.iter().enumerate() {
            self.nodes[c as usize].parent = parent;
            self.nodes[c as usize].child_index = i as u32;
        }
        let mid = self.containers.len() as u32;
        self.containers.push(ContainerMeta {
            visible_rows: 1,
            uniform_vr: NIL,
            start,
            len,
        });
        self.nodes[parent as usize].payload = mid;
    }

    fn ensure_container_meta(&mut self, parent: NodeId) -> u32 {
        let payload = self.nodes[parent as usize].payload;
        if payload != NIL {
            return payload;
        }
        let mid = self.containers.len() as u32;
        self.containers.push(ContainerMeta {
            visible_rows: 1,
            uniform_vr: NIL,
            start: 0,
            len: 0,
        });
        self.nodes[parent as usize].payload = mid;
        mid
    }

    fn children_mut_vec(&mut self, parent: NodeId) -> &mut Vec<NodeId> {
        let mid = self.ensure_container_meta(parent);
        if !self.edited_children.contains_key(&mid) {
            let meta = self.containers[mid as usize];
            let start = meta.start as usize;
            let end = start + meta.len as usize;
            let vec = self.child_pool[start..end].to_vec();
            self.edited_children.insert(mid, vec);
        }
        self.edited_children.get_mut(&mid).unwrap()
    }

    pub fn finish_load(&mut self, source: SourceKind) {
        self.source = source;
        let root = self.root;
        if root != NIL && self.nodes[root as usize].kind().is_container() {
            self.nodes[root as usize].set_collapsed(false);
            self.refresh_visible(root);
        }
        self.shrink_after_load();
    }

    pub fn shrink_after_load(&mut self) {
        // Release the string interning hash table; rebuilt lazily only if edited.
        self.intern_slots = Vec::new();
        self.intern_count = 0;
        self.nodes.shrink_to_fit();
        self.containers.shrink_to_fit();
        self.child_pool.shrink_to_fit();
        self.strings.shrink_to_fit();
    }

    pub(crate) fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            nodes: self.nodes.len(),
            containers: self.containers.len(),
            child_pool: self.child_pool.len(),
            strings: self.strings.len(),
            live_nodes: self.live_nodes,
            counts: self.counts,
            max_depth: self.max_depth,
            warnings: self.warnings.len(),
            duplicate_keys: self.duplicate_keys,
            lone_surrogates: self.lone_surrogates,
            has_non_ascii: self.has_non_ascii,
        }
    }

    pub(crate) fn rollback(&mut self, cp: Checkpoint) {
        self.nodes.truncate(cp.nodes);
        self.containers.truncate(cp.containers);
        self.child_pool.truncate(cp.child_pool);
        self.strings.truncate(cp.strings);
        self.intern_slots = Vec::new();
        self.intern_count = 0;
        self.live_nodes = cp.live_nodes;
        self.counts = cp.counts;
        self.max_depth = cp.max_depth;
        self.warnings.truncate(cp.warnings);
        self.duplicate_keys = cp.duplicate_keys;
        self.lone_surrogates = cp.lone_surrogates;
        self.has_non_ascii = cp.has_non_ascii;
    }

    fn snap(&self, id: NodeId) -> ValueSnap {
        let n = &self.nodes[id as usize];
        ValueSnap {
            kind: n.kind(),
            payload: n.payload,
            bool_value: n.bool_value(),
        }
    }

    pub fn apply_transaction(&mut self, tx: &Transaction) {
        for op in &tx.ops {
            self.apply_edit(*op);
        }
        self.generation = self.generation.wrapping_add(1);
    }

    fn apply_edit(&mut self, op: Edit) {
        match op {
            Edit::SetValue { id, after } => {
                let old = self.nodes[id as usize].kind();
                if old != after.kind {
                    self.counts.bump(old, -1);
                    self.counts.bump(after.kind, 1);
                }
                let n = &mut self.nodes[id as usize];
                n.set_kind(after.kind);
                n.payload = after.payload;
                n.set_bool_value(after.bool_value);
                if !after.kind.is_container() {
                    n.set_collapsed(false);
                }
            }
            Edit::SetKey { id, after } => {
                self.nodes[id as usize].key = after.unwrap_or(NIL);
            }
            Edit::Attach { parent, index, child } => {
                self.attach_at(parent, index as usize, child);
                self.refresh_up(parent);
            }
            Edit::Detach { parent, index, child } => {
                let got = self.detach_at(parent, index as usize);
                debug_assert_eq!(got, child);
                self.mark_deleted_recursive(child);
                self.refresh_up(parent);
            }
            Edit::SetRoot { current } => {
                let previous = self.root;
                self.root = current;
                if previous != current && previous != NIL {
                    self.mark_deleted_recursive(previous);
                }
                self.unmark_deleted_recursive(current);
                if self.nodes[current as usize].kind().is_container() {
                    self.refresh_visible(current);
                }
            }
        }
    }

    fn attach_at(&mut self, parent: NodeId, index: usize, child: NodeId) {
        let len = {
            let children = self.children_mut_vec(parent);
            let index = index.min(children.len());
            children.insert(index, child);
            children.len()
        };
        for i in index..len {
            let c = self.children(parent)[i];
            self.nodes[c as usize].child_index = i as u32;
        }
        self.nodes[child as usize].parent = parent;
        self.unmark_deleted_recursive(child);
    }

    fn detach_at(&mut self, parent: NodeId, index: usize) -> NodeId {
        let (child, len) = {
            let children = self.children_mut_vec(parent);
            let child = children.remove(index);
            (child, children.len())
        };
        for i in index..len {
            let c = self.children(parent)[i];
            self.nodes[c as usize].child_index = i as u32;
        }
        self.nodes[child as usize].parent = NIL;
        child
    }

    fn mark_deleted_recursive(&mut self, id: NodeId) {
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            if self.nodes[n as usize].is_deleted() {
                continue;
            }
            self.nodes[n as usize].set_deleted(true);
            self.live_nodes = self.live_nodes.saturating_sub(1);
            self.counts.bump(self.nodes[n as usize].kind(), -1);
            let children = self.children(n);
            for i in 0..children.len() {
                stack.push(self.children(n)[i]);
            }
        }
    }

    fn unmark_deleted_recursive(&mut self, id: NodeId) {
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            if self.nodes[n as usize].is_deleted() {
                self.nodes[n as usize].set_deleted(false);
                self.live_nodes += 1;
                self.counts.bump(self.nodes[n as usize].kind(), 1);
            }
            let len = self.children(n).len();
            for i in 0..len {
                stack.push(self.children(n)[i]);
            }
        }
    }

    pub fn toggle_collapsed(&mut self, id: NodeId) -> bool {
        let Some(n) = self.nodes.get_mut(id as usize) else {
            return false;
        };
        if n.is_deleted() || !n.kind().is_container() {
            return false;
        }
        let next = !n.is_collapsed();
        n.set_collapsed(next);
        self.refresh_up(id);
        true
    }

    pub fn collapse_all(&mut self) {
        let root = self.root;
        for node in &mut self.nodes {
            if !node.is_deleted() && node.kind().is_container() {
                node.set_collapsed(true);
                if let Some(mid) = node.meta_id() {
                    self.containers[mid as usize].visible_rows = 1;
                    self.containers[mid as usize].uniform_vr = NIL;
                }
            }
        }
        self.prefixes.clear();
        if root != NIL {
            self.nodes[root as usize].set_collapsed(false);
            self.refresh_visible(root);
        }
    }

    pub fn expand_all(&mut self) {
        for node in &mut self.nodes {
            if !node.is_deleted() && node.kind().is_container() {
                node.set_collapsed(false);
            }
        }
        self.recompute_postorder();
    }

    /// Expand containers whose depth is strictly less than `depth`.
    /// Depth 1 keeps only the root open.
    pub fn expand_to_depth(&mut self, depth: u32) {
        if self.root == NIL {
            return;
        }
        self.prefixes.clear();
        self.refresh_subtree(self.root, Some(depth));
    }

    pub(crate) fn recompute_postorder(&mut self) {
        let root = self.root;
        if root == NIL {
            return;
        }
        self.prefixes.clear();
        self.refresh_subtree(root, None);
    }

    fn refresh_up(&mut self, mut id: NodeId) {
        loop {
            self.refresh_visible(id);
            let parent = self.nodes[id as usize].parent;
            if parent == NIL {
                break;
            }
            id = parent;
        }
    }

    fn refresh_visible(&mut self, id: NodeId) {
        let node = self.nodes[id as usize];
        let Some(mid) = node.meta_id() else {
            self.prefixes.remove(&id);
            return;
        };
        let len = self.children(id).len();
        if node.is_deleted() || !node.kind().is_container() || node.is_collapsed() || len == 0 {
            self.containers[mid as usize].visible_rows = if node.is_deleted() { 0 } else { 1 };
            self.containers[mid as usize].uniform_vr = NIL;
            self.prefixes.remove(&id);
            return;
        }
        let mut child_rows = 0u32;
        let mut uniform: u32 = NIL;
        let mut is_uniform = true;
        let mut sums = None;
        for i in 0..len {
            let c = self.children(id)[i];
            let vr = self.node_visible_rows(c) as u32;
            if i == 0 {
                uniform = vr;
            } else if is_uniform && uniform != vr {
                is_uniform = false;
                if len > 48 {
                    let mut prefix = self.prefixes.remove(&id).unwrap_or_default();
                    prefix.clear();
                    prefix.reserve(len);
                    prefix.extend((1..=i as u32).map(|n| n.saturating_mul(uniform)));
                    sums = Some(prefix);
                }
            }
            child_rows = child_rows.saturating_add(vr);
            if let Some(prefix) = &mut sums {
                prefix.push(child_rows);
            }
        }
        self.containers[mid as usize].visible_rows = child_rows.saturating_add(2);
        self.containers[mid as usize].uniform_vr = if is_uniform { uniform } else { NIL };
        if let Some(sums) = sums {
            self.prefixes.insert(id, sums);
        } else {
            self.prefixes.remove(&id);
        }
    }

    pub fn locate(&self, mut target: u64) -> Option<Located> {
        let root = self.root;
        let root_node = self.nodes.get(root as usize)?;
        if root_node.is_deleted() || target >= self.node_visible_rows(root) {
            return None;
        }
        let mut id = root;
        let mut depth = 0u32;
        loop {
            if target == 0 {
                return Some(Located {
                    id,
                    depth,
                    closing: false,
                });
            }
            if target + 1 == self.node_visible_rows(id) && self.is_expanded(id) {
                return Some(Located {
                    id,
                    depth,
                    closing: true,
                });
            }
            target -= 1;
            let (child, inner) = self.child_at_offset(id, target)?;
            id = child;
            target = inner;
            depth = depth.saturating_add(1);
            if depth > 100_000 {
                return None;
            }
        }
    }

    fn child_at_offset(&self, id: NodeId, offset: u64) -> Option<(NodeId, u64)> {
        let node = self.nodes.get(id as usize)?;
        let mid = node.meta_id()?;
        let children = self.children(id);
        if node.is_collapsed() || children.is_empty() {
            return None;
        }
        let meta = self.containers[mid as usize];
        if meta.uniform_vr != NIL {
            let vr = meta.uniform_vr as u64;
            if vr == 0 {
                return None;
            }
            let idx = offset / vr;
            if idx >= children.len() as u64 {
                return None;
            }
            return Some((children[idx as usize], offset % vr));
        }
        if let Some(prefix) = self.prefixes.get(&id) {
            let off32 = offset.min(u32::MAX as u64) as u32;
            let idx = prefix.partition_point(|&s| s <= off32);
            if idx >= children.len() {
                return None;
            }
            let prev = if idx == 0 { 0 } else { prefix[idx - 1] as u64 };
            return Some((children[idx], offset - prev));
        }
        let mut off = offset;
        for &c in children {
            let vr = self.node_visible_rows(c);
            if off < vr {
                return Some((c, off));
            }
            off -= vr;
        }
        None
    }

    pub fn next_row(&self, loc: Located) -> Option<Located> {
        if !loc.closing && self.is_expanded(loc.id) {
            return Some(Located {
                id: self.children(loc.id)[0],
                depth: loc.depth + 1,
                closing: false,
            });
        }
        let node = self.nodes.get(loc.id as usize)?;
        let parent = self.parent_of(loc.id)?;
        let siblings = self.children(parent);
        if let Some(&id) = siblings.get(node.child_index as usize + 1) {
            return Some(Located {
                id,
                depth: loc.depth,
                closing: false,
            });
        }
        Some(Located {
            id: parent,
            depth: loc.depth - 1,
            closing: true,
        })
    }

    pub fn row_of(&self, id: NodeId) -> Option<u64> {
        let node = self.nodes.get(id as usize)?;
        if node.is_deleted() {
            return None;
        }
        let mut row = 0u64;
        let mut cur = id;
        loop {
            let parent = self.nodes[cur as usize].parent;
            if parent == NIL {
                break;
            }
            if self.nodes[parent as usize].is_collapsed() {
                return None;
            }
            let idx = self.nodes[cur as usize].child_index as usize;
            row = row.saturating_add(self.preceding_visible(parent, idx)?);
            row = row.saturating_add(1);
            cur = parent;
        }
        Some(row)
    }

    fn preceding_visible(&self, parent: NodeId, idx: usize) -> Option<u64> {
        let node = self.nodes.get(parent as usize)?;
        let mid = node.meta_id()?;
        let meta = self.containers[mid as usize];
        if meta.uniform_vr != NIL {
            return Some((meta.uniform_vr as u64).saturating_mul(idx as u64));
        }
        if let Some(prefix) = self.prefixes.get(&parent) {
            if idx == 0 {
                return Some(0);
            }
            return prefix.get(idx - 1).map(|&v| v as u64);
        }
        let children = self.children(parent);
        let mut sum = 0u64;
        for i in 0..idx {
            let c = children.get(i).copied()?;
            sum = sum.saturating_add(self.node_visible_rows(c));
        }
        Some(sum)
    }

    pub fn reveal(&mut self, id: NodeId) -> Option<u64> {
        if self.nodes.get(id as usize)?.is_deleted() {
            return None;
        }
        let mut parent = self.nodes[id as usize].parent;
        while parent != NIL {
            self.nodes[parent as usize].set_collapsed(false);
            parent = self.nodes[parent as usize].parent;
        }
        let parent = self.nodes[id as usize].parent;
        if parent != NIL {
            self.refresh_up(parent);
        }
        self.row_of(id)
    }

    pub fn parent_of(&self, id: NodeId) -> Option<NodeId> {
        let parent = self.nodes.get(id as usize)?.parent;
        if parent == NIL { None } else { Some(parent) }
    }

    pub fn subtree_at_least(&self, id: NodeId, limit: u64) -> u64 {
        let mut n = 0u64;
        let mut cur = id;
        loop {
            n += 1;
            if n >= limit {
                return n;
            }
            if let Some(&child) = self.children(cur).first() {
                cur = child;
                continue;
            }
            loop {
                if cur == id {
                    return n;
                }
                let node = &self.nodes[cur as usize];
                let parent = node.parent;
                if let Some(&next) = self.children(parent).get(node.child_index as usize + 1) {
                    cur = next;
                    break;
                }
                cur = parent;
            }
        }
    }

    pub fn depth_of(&self, id: NodeId) -> u32 {
        let mut d = 0u32;
        let mut cur = id;
        while let Some(node) = self.nodes.get(cur as usize) {
            if node.parent == NIL {
                break;
            }
            d = d.saturating_add(1);
            cur = node.parent;
        }
        d
    }

    pub fn json_path(&self, id: NodeId) -> String {
        let mut parts = Vec::new();
        let mut cur = id;
        while let Some(node) = self.nodes.get(cur as usize) {
            let parent = node.parent;
            if parent == NIL {
                break;
            }
            let parent_node = &self.nodes[parent as usize];
            if parent_node.kind() == Kind::Array {
                parts.push(format!("[{}]", node.child_index));
            } else if let Some(k) = node.key() {
                let key = self.str(k);
                if is_path_ident(key) {
                    parts.push(format!(".{key}"));
                } else {
                    parts.push(format!("[{}]", quote_json(key)));
                }
            }
            cur = parent;
        }
        parts.reverse();
        let mut out = String::from("$");
        for p in parts {
            out.push_str(&p);
        }
        out
    }

    pub fn json_pointer(&self, id: NodeId) -> String {
        let mut parts = Vec::new();
        let mut cur = id;
        while let Some(node) = self.nodes.get(cur as usize) {
            let parent = node.parent;
            if parent == NIL {
                break;
            }
            let parent_node = &self.nodes[parent as usize];
            if parent_node.kind() == Kind::Array {
                parts.push(node.child_index.to_string());
            } else if let Some(k) = node.key() {
                parts.push(escape_pointer(self.str(k)));
            }
            cur = parent;
        }
        parts.reverse();
        if parts.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        for p in parts {
            out.push('/');
            out.push_str(&p);
        }
        out
    }

    pub fn resolve_path(&self, raw: &str) -> Result<NodeId, String> {
        let text = raw.trim();
        if text.is_empty() || text == "$" || text == "/" {
            return Ok(self.root);
        }
        if text.starts_with('/') {
            return self.resolve_pointer(text);
        }
        let mut s = text;
        if let Some(rest) = s.strip_prefix('$') {
            s = rest;
        }
        let mut id = self.root;
        let bytes = s.as_bytes();
        let mut i = 0;
        if s.is_empty() {
            return Ok(id);
        }
        while i < bytes.len() {
            if bytes[i] == b'.' {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != b'.' && bytes[i] != b'[' {
                    i += 1;
                }
                if start == i {
                    return Err("路径中有空的键".into());
                }
                let key = &s[start..i];
                id = self.child_by_key(id, key)?;
            } else if bytes[i] == b'[' {
                i += 1;
                if i >= bytes.len() {
                    return Err("路径在 '[' 处结束".into());
                }
                if bytes[i] == b'"' || bytes[i] == b'\'' {
                    let quote = bytes[i];
                    i += 1;
                    let start = i;
                    while i < bytes.len() && bytes[i] != quote {
                        i += 1;
                    }
                    if i >= bytes.len() {
                        return Err("路径字符串未闭合".into());
                    }
                    let key = &s[start..i];
                    i += 1;
                    if i >= bytes.len() || bytes[i] != b']' {
                        return Err("路径缺少 ']'".into());
                    }
                    i += 1;
                    id = self.child_by_key(id, key)?;
                } else {
                    let start = i;
                    while i < bytes.len() && bytes[i] != b']' {
                        i += 1;
                    }
                    if i >= bytes.len() {
                        return Err("路径缺少 ']'".into());
                    }
                    let token = &s[start..i];
                    i += 1;
                    let index: usize = token
                        .parse()
                        .map_err(|_| format!("无效数组下标 {token}"))?;
                    id = self.child_by_index(id, index)?;
                }
            } else {
                return Err("路径应以 '$'、'/'、'.' 或 '[' 开始".into());
            }
        }
        Ok(id)
    }

    fn resolve_pointer(&self, pointer: &str) -> Result<NodeId, String> {
        if pointer.is_empty() {
            return Ok(self.root);
        }
        if !pointer.starts_with('/') {
            return Err("JSON Pointer 必须以 / 开头".into());
        }
        let mut id = self.root;
        for token in pointer.split('/').skip(1) {
            let key = unescape_pointer(token);
            let node = self.node(id).ok_or("节点不存在")?;
            id = if node.kind() == Kind::Array {
                let index: usize = key
                    .parse()
                    .map_err(|_| format!("无效数组下标 {key}"))?;
                self.child_by_index(id, index)?
            } else {
                self.child_by_key(id, &key)?
            };
        }
        Ok(id)
    }

    fn child_by_key(&self, id: NodeId, key: &str) -> Result<NodeId, String> {
        let node = self.node(id).ok_or("节点不存在")?;
        if node.kind() != Kind::Object {
            return Err(format!("节点不是对象，无法读取键 {key}"));
        }
        for &c in self.children(id) {
            if self.key_str(c) == Some(key) {
                return Ok(c);
            }
        }
        Err(format!("找不到键 {key}"))
    }

    fn child_by_index(&self, id: NodeId, index: usize) -> Result<NodeId, String> {
        let node = self.node(id).ok_or("节点不存在")?;
        if node.kind() != Kind::Array {
            return Err("节点不是数组".into());
        }
        self.children(id)
            .get(index)
            .copied()
            .ok_or_else(|| format!("数组下标 {index} 越界"))
    }

    pub fn search_step(&self, job: &mut SearchJob, budget: usize) {
        if job.done {
            return;
        }
        if job.generation != self.generation {
            job.hits.clear();
            job.next = 0;
            job.done = job.needle.is_empty();
            job.capped = false;
            job.generation = self.generation;
        }
        if job.needle.is_empty() {
            job.done = true;
            return;
        }
        let end = (job.next + budget).min(self.nodes.len());
        for i in job.next..end {
            if job.hits.len() >= 50_000 {
                job.capped = true;
                job.done = true;
                job.next = i;
                return;
            }
            let node = &self.nodes[i];
            if node.is_deleted() {
                continue;
            }
            if self.node_matches(node, job) {
                job.hits.push(i as NodeId);
            }
        }
        job.next = end;
        job.done = end == self.nodes.len();
    }

    fn node_matches(&self, node: &Node, job: &SearchJob) -> bool {
        if job.keys {
            if let Some(k) = node.key() {
                if contains_text(self.str(k), job) {
                    return true;
                }
            }
        }
        if job.values {
            match node.kind() {
                Kind::Null => return contains_text("null", job),
                Kind::Bool => {
                    return contains_text(if node.bool_value() { "true" } else { "false" }, job);
                }
                Kind::Number | Kind::String => {
                    if let Some(v) = node.value() {
                        return contains_text(self.str(v), job);
                    }
                }
                Kind::Array | Kind::Object => {}
            }
        }
        false
    }

    pub fn prepare_transaction(&self, label: &'static str, ops: Vec<Edit>) -> (Transaction, Transaction) {
        let tx = Transaction { label, ops };
        let undo = self.preview_inverse(&tx);
        (tx, undo)
    }

    fn preview_inverse(&self, tx: &Transaction) -> Transaction {
        let mut ops = Vec::with_capacity(tx.ops.len());
        for op in tx.ops.iter().rev() {
            let inverse = match *op {
                Edit::SetValue { id, .. } => Edit::SetValue {
                    id,
                    after: self.snap(id),
                },
                Edit::SetKey { id, .. } => Edit::SetKey {
                    id,
                    after: self.nodes[id as usize].key(),
                },
                Edit::Attach { parent, index, child } => Edit::Detach {
                    parent,
                    index,
                    child,
                },
                Edit::Detach { parent, index, child } => Edit::Attach {
                    parent,
                    index,
                    child,
                },
                Edit::SetRoot { .. } => Edit::SetRoot { current: self.root },
            };
            ops.push(inverse);
        }
        Transaction {
            label: tx.label,
            ops,
        }
    }

    pub fn set_null(&self, id: NodeId) -> Result<(Transaction, Transaction), String> {
        self.change_kind(id, Kind::Null)
    }

    pub fn set_bool(&self, id: NodeId, value: bool) -> Result<(Transaction, Transaction), String> {
        let node = self.node(id).ok_or("节点不存在")?;
        if node.kind() != Kind::Bool {
            return self.change_kind(id, Kind::Bool).map(|(mut tx, undo)| {
                if let Some(Edit::SetValue { after, .. }) = tx.ops.last_mut() {
                    after.bool_value = value;
                }
                (tx, undo)
            });
        }
        let after = ValueSnap {
            kind: Kind::Bool,
            payload: NIL,
            bool_value: value,
        };
        Ok(self.prepare_transaction("修改布尔值", vec![Edit::SetValue { id, after }]))
    }

    pub fn set_number(&mut self, id: NodeId, lexical: &str) -> Result<(Transaction, Transaction), String> {
        if !is_json_number(lexical) {
            return Err("不是合法的 JSON 数字".into());
        }
        let sid = self.intern(lexical);
        let after = ValueSnap {
            kind: Kind::Number,
            payload: sid,
            bool_value: false,
        };
        let node = self.node(id).ok_or("节点不存在")?;
        if node.kind().is_container() && !self.children(id).is_empty() {
            return self.replace_value_clearing_children(id, after, "修改数字");
        }
        Ok(self.prepare_transaction("修改数字", vec![Edit::SetValue { id, after }]))
    }

    pub fn set_string(&mut self, id: NodeId, text: &str) -> Result<(Transaction, Transaction), String> {
        let sid = self.intern(text);
        let after = ValueSnap {
            kind: Kind::String,
            payload: sid,
            bool_value: false,
        };
        let node = self.node(id).ok_or("节点不存在")?;
        if node.kind().is_container() && !self.children(id).is_empty() {
            return self.replace_value_clearing_children(id, after, "修改字符串");
        }
        Ok(self.prepare_transaction("修改字符串", vec![Edit::SetValue { id, after }]))
    }

    pub fn rename_key(&mut self, id: NodeId, key: &str) -> Result<(Transaction, Transaction), String> {
        let node = self.node(id).ok_or("节点不存在")?;
        let parent = node.parent;
        if parent == NIL || self.nodes[parent as usize].kind() != Kind::Object {
            return Err("只有对象字段可以重命名".into());
        }
        let sid = self.intern(key);
        Ok(self.prepare_transaction("重命名", vec![Edit::SetKey { id, after: Some(sid) }]))
    }

    pub fn change_kind(&self, id: NodeId, kind: Kind) -> Result<(Transaction, Transaction), String> {
        let node = self.node(id).ok_or("节点不存在")?;
        if node.kind() == kind {
            return Err("类型没有变化".into());
        }
        let mut after = default_snap(kind);
        if node.kind().is_container() && kind.is_container() {
            after.payload = node.payload;
            return Ok(self.prepare_transaction("更改类型", vec![Edit::SetValue { id, after }]));
        }
        if node.kind().is_container() && !self.children(id).is_empty() && !kind.is_container() {
            self.replace_value_clearing_children(id, after, "更改类型")
        } else {
            Ok(self.prepare_transaction("更改类型", vec![Edit::SetValue { id, after }]))
        }
    }

    pub fn change_kind_mut(&mut self, id: NodeId, kind: Kind) -> Result<(Transaction, Transaction), String> {
        let node = self.node(id).ok_or("节点不存在")?;
        if node.kind() == kind {
            return Err("类型没有变化".into());
        }
        let container = node.kind().is_container();
        let existing_payload = node.payload;
        let child_count = self.children(id).len();
        let missing: Vec<NodeId> = if kind == Kind::Object && container {
            self.children(id)
                .iter()
                .copied()
                .filter(|c| self.nodes[*c as usize].key().is_none())
                .collect()
        } else {
            Vec::new()
        };
        let mut after = self.default_snap_mut(kind);
        if container && kind.is_container() {
            after.payload = existing_payload;
        }
        if container && kind == Kind::Object {
            let mut ops = Vec::new();
            for (n, child) in missing.into_iter().enumerate() {
                let key = self.intern_owned(format!("key{n}"));
                ops.push(Edit::SetKey {
                    id: child,
                    after: Some(key),
                });
            }
            ops.push(Edit::SetValue { id, after });
            return Ok(self.prepare_transaction("更改类型", ops));
        }
        if container && !kind.is_container() && child_count > 0 {
            return self.replace_value_clearing_children(id, after, "更改类型");
        }
        Ok(self.prepare_transaction("更改类型", vec![Edit::SetValue { id, after }]))
    }

    fn default_snap_mut(&mut self, kind: Kind) -> ValueSnap {
        match kind {
            Kind::Number => ValueSnap {
                kind,
                payload: self.intern("0"),
                bool_value: false,
            },
            Kind::String => ValueSnap {
                kind,
                payload: self.intern(""),
                bool_value: false,
            },
            Kind::Bool | Kind::Null | Kind::Array | Kind::Object => ValueSnap {
                kind,
                payload: NIL,
                bool_value: false,
            },
        }
    }

    fn replace_value_clearing_children(
        &self,
        id: NodeId,
        after: ValueSnap,
        label: &'static str,
    ) -> Result<(Transaction, Transaction), String> {
        let _node = self.node(id).ok_or("节点不存在")?;
        let children = self.children(id);
        let mut ops = Vec::with_capacity(children.len() + 1);
        for index in (0..children.len()).rev() {
            ops.push(Edit::Detach {
                parent: id,
                index: index as u32,
                child: children[index],
            });
        }
        ops.push(Edit::SetValue { id, after });
        Ok(self.prepare_transaction(label, ops))
    }

    pub fn delete_node(&self, id: NodeId) -> Result<(Transaction, Transaction), String> {
        let node = self.node(id).ok_or("节点不存在")?;
        let parent = node.parent;
        if parent == NIL {
            return Err("不能删除根节点，可以清空其子节点或替换 JSON".into());
        }
        let index = node.child_index;
        Ok(self.prepare_transaction(
            "删除节点",
            vec![Edit::Detach {
                parent,
                index,
                child: id,
            }],
        ))
    }

    pub fn insert_child_with_value(
        &mut self,
        parent: NodeId,
        index: Option<usize>,
        key: Option<&str>,
        child: NodeId,
    ) -> Result<(NodeId, Transaction, Transaction), String> {
        let node = self.node(parent).ok_or("父节点不存在")?;
        if !node.kind().is_container() {
            return Err("只能向数组或对象添加子节点".into());
        }
        let key_id = if node.kind() == Kind::Object {
            let raw = key.unwrap_or("");
            let unique = if raw.is_empty() {
                self.unique_key(parent, "field")
            } else {
                raw.to_string()
            };
            self.intern_owned(unique)
        } else {
            NIL
        };
        self.nodes[child as usize].key = key_id;
        self.nodes[child as usize].parent = parent;
        let index = index.unwrap_or(self.children(parent).len());
        let (tx, undo) = self.prepare_transaction(
            "添加节点",
            vec![Edit::Attach {
                parent,
                index: index as u32,
                child,
            }],
        );
        Ok((child, tx, undo))
    }

    pub fn insert_child(
        &mut self,
        parent: NodeId,
        index: Option<usize>,
        key: Option<&str>,
        kind: Kind,
    ) -> Result<(NodeId, Transaction, Transaction), String> {
        let node = self.node(parent).ok_or("父节点不存在")?;
        if !node.kind().is_container() {
            return Err("只能向数组或对象添加子节点".into());
        }
        let key_id = if node.kind() == Kind::Object {
            let raw = key.unwrap_or("");
            let unique = if raw.is_empty() {
                self.unique_key(parent, "field")
            } else {
                raw.to_string()
            };
            Some(self.intern_owned(unique))
        } else {
            None
        };
        let child = self.alloc(kind, parent, key_id);
        apply_default_value(self, child, kind);
        let index = index.unwrap_or(self.children(parent).len());
        let (tx, undo) = self.prepare_transaction(
            "添加节点",
            vec![Edit::Attach {
                parent,
                index: index as u32,
                child,
            }],
        );
        Ok((child, tx, undo))
    }

    fn unique_key(&self, parent: NodeId, base: &str) -> String {
        let children = self.children(parent);
        let mut taken = Vec::new();
        for &c in children {
            if let Some(k) = self.key_str(c) {
                taken.push(k);
            }
        }
        if !taken.iter().any(|&k| k == base) {
            return base.to_string();
        }
        let mut n = 2u32;
        loop {
            let candidate = format!("{base}{n}");
            if !taken.iter().any(|&k| k == candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    pub fn duplicate(&mut self, id: NodeId) -> Result<(NodeId, Transaction, Transaction), String> {
        let node = self.node(id).ok_or("节点不存在")?;
        let parent = node.parent;
        if parent == NIL {
            return Err("不能复制根节点，请导出 JSON".into());
        }
        if self.subtree_at_least(id, 300_000) >= 300_000 {
            return Err("子树超过 30 万节点，请导出 JSON 而不是复制".into());
        }
        let index = node.child_index as usize + 1;
        let orig_key = node.key();
        let clone = self.clone_subtree(id);
        if self.nodes[parent as usize].kind() == Kind::Object {
            if let Some(k) = orig_key {
                let unique = self.unique_key(parent, &format!("{}_copy", self.str(k)));
                let sid = self.intern_owned(unique);
                self.nodes[clone as usize].key = sid;
            }
        } else {
            self.nodes[clone as usize].key = NIL;
        }
        let (tx, undo) = self.prepare_transaction(
            "复制节点",
            vec![Edit::Attach {
                parent,
                index: index as u32,
                child: clone,
            }],
        );
        Ok((clone, tx, undo))
    }

    fn clone_subtree(&mut self, id: NodeId) -> NodeId {
        let new_root = self.clone_shallow(id);
        let mut stack = vec![(id, new_root)];
        while let Some((old, new_id)) = stack.pop() {
            let len = self.children(old).len();
            if len > 0 {
                let mut cloned_children = Vec::with_capacity(len);
                for i in 0..len {
                    let c = self.children(old)[i];
                    let nc = self.clone_shallow(c);
                    cloned_children.push(nc);
                    stack.push((c, nc));
                }
                self.set_parsed_children(new_id, &cloned_children);
            }
        }
        self.refresh_subtree(new_root, None);
        new_root
    }

    fn clone_shallow(&mut self, id: NodeId) -> NodeId {
        let n = self.nodes[id as usize];
        let kind = n.kind();
        let new_id = self.alloc(kind, NIL, n.key());
        let node = &mut self.nodes[new_id as usize];
        if !kind.is_container() {
            node.payload = n.payload;
        }
        node.set_bool_value(n.bool_value());
        node.set_collapsed(n.is_collapsed());
        new_id
    }

    fn refresh_subtree(&mut self, id: NodeId, expand_to: Option<u32>) {
        // Keep only the ancestors of the current node, including their
        // next child index. Wide arrays do not grow the traversal stack.
        let mut stack = vec![(id, 0)];
        while let Some((cur, next_child)) = stack.last_mut() {
            let cur = *cur;
            if let Some(&child) = self.children(cur).get(*next_child) {
                *next_child += 1;
                if !self.nodes[child as usize].is_deleted() {
                    stack.push((child, 0));
                }
                continue;
            }
            stack.pop();
            if let Some(limit) = expand_to {
                let node = &mut self.nodes[cur as usize];
                if node.kind().is_container() {
                    node.set_collapsed(stack.len() >= limit as usize);
                }
            }
            self.refresh_visible(cur);
        }
    }

    pub fn adopt_root(&mut self, new_root: NodeId) -> (Transaction, Transaction) {
        self.prepare_transaction("替换根节点", vec![Edit::SetRoot { current: new_root }])
    }

    pub fn replace_child(&self, old: NodeId, new_id: NodeId) -> Result<(Transaction, Transaction), String> {
        let node = self.node(old).ok_or("节点不存在")?;
        let parent = node.parent;
        if parent == NIL {
            return Err("根节点请使用替换根".into());
        }
        let index = node.child_index;
        let key = node.key();
        let ops = vec![
            Edit::SetKey {
                id: new_id,
                after: key,
            },
            Edit::Detach {
                parent,
                index,
                child: old,
            },
            Edit::Attach {
                parent,
                index,
                child: new_id,
            },
        ];
        Ok(self.prepare_transaction("替换节点", ops))
    }

    pub fn write_json<W: Write>(&self, w: &mut W, pretty: bool) -> io::Result<()> {
        if self.root == NIL {
            return Ok(());
        }
        self.write_node(w, self.root, pretty, 0)
    }

    pub fn write_node<W: Write>(&self, w: &mut W, id: NodeId, pretty: bool, depth: usize) -> io::Result<()> {
        let node = &self.nodes[id as usize];
        match node.kind() {
            Kind::Null => w.write_all(b"null"),
            Kind::Bool => w.write_all(if node.bool_value() { b"true" } else { b"false" }),
            Kind::Number => {
                let text = node.value().map(|id| self.str(id)).unwrap_or("0");
                w.write_all(text.as_bytes())
            }
            Kind::String => write_escaped(w, node.value().map(|id| self.str(id)).unwrap_or("")),
            Kind::Array => self.write_container(w, id, pretty, depth, true),
            Kind::Object => self.write_container(w, id, pretty, depth, false),
        }
    }

    fn write_container<W: Write>(
        &self,
        w: &mut W,
        id: NodeId,
        pretty: bool,
        depth: usize,
        array: bool,
    ) -> io::Result<()> {
        let open = if array { b"[" } else { b"{" };
        let close = if array { b"]" } else { b"}" };
        let children = self.children(id);
        if children.is_empty() {
            w.write_all(open)?;
            return w.write_all(close);
        }
        w.write_all(open)?;
        for (i, &c) in children.iter().enumerate() {
            if i > 0 {
                w.write_all(b",")?;
            }
            if pretty {
                write_indent(w, depth + 1)?;
            }
            if !array {
                if let Some(k) = self.nodes[c as usize].key() {
                    write_escaped(w, self.str(k))?;
                } else {
                    write_escaped(w, "")?;
                }
                w.write_all(if pretty { b": " } else { b":" })?;
            }
            self.write_node(w, c, pretty, depth + 1)?;
        }
        if pretty {
            write_indent(w, depth)?;
        }
        w.write_all(close)
    }

    pub fn to_compact_string(&self, id: NodeId) -> String {
        let mut buf = Vec::new();
        let _ = self.write_node(&mut buf, id, false, 0);
        String::from_utf8(buf).unwrap_or_default()
    }

    pub fn to_pretty_string(&self, id: NodeId) -> String {
        let mut buf = Vec::new();
        let _ = self.write_node(&mut buf, id, true, 0);
        String::from_utf8(buf).unwrap_or_default()
    }

    pub fn to_bounded_json(&self, id: NodeId, pretty: bool, max_bytes: usize) -> Option<String> {
        let mut buffer = BoundedJson {
            bytes: Vec::new(),
            max_bytes,
        };
        self.write_node(&mut buffer, id, pretty, 0).ok()?;
        String::from_utf8(buffer.bytes).ok()
    }
}

struct BoundedJson {
    bytes: Vec<u8>,
    max_bytes: usize,
}

impl Write for BoundedJson {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.max_bytes - self.bytes.len() {
            return Err(io::ErrorKind::WriteZero.into());
        }
        self.bytes.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn apply_default_value(doc: &mut Document, id: NodeId, kind: Kind) {
    match kind {
        Kind::Null => {}
        Kind::Bool => doc.nodes[id as usize].set_bool_value(false),
        Kind::Number => {
            let sid = doc.intern("0");
            doc.nodes[id as usize].payload = sid;
        }
        Kind::String => {
            let sid = doc.intern("");
            doc.nodes[id as usize].payload = sid;
        }
        Kind::Array | Kind::Object => {
            doc.nodes[id as usize].set_collapsed(false);
        }
    }
}

fn default_snap(kind: Kind) -> ValueSnap {
    ValueSnap {
        kind,
        payload: NIL,
        bool_value: false,
    }
}

fn hash_str(s: &str) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &b in s.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn is_json_number(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() {
        return false;
    }
    let mut i = 0;
    if b[0] == b'-' {
        i = 1;
        if i >= b.len() {
            return false;
        }
    }
    if b[i] == b'0' {
        i += 1;
    } else if b[i].is_ascii_digit() {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    } else {
        return false;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    i == b.len()
}

fn is_path_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

pub(crate) fn quote_json(s: &str) -> String {
    let mut out = String::from("\"");
    push_escaped(&mut out, s);
    out.push('"');
    out
}

fn push_escaped(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
}

fn write_escaped<W: Write>(w: &mut W, s: &str) -> io::Result<()> {
    w.write_all(b"\"")?;
    let mut buf = [0u8; 4];
    for ch in s.chars() {
        match ch {
            '"' => w.write_all(b"\\\"")?,
            '\\' => w.write_all(b"\\\\")?,
            '\n' => w.write_all(b"\\n")?,
            '\r' => w.write_all(b"\\r")?,
            '\t' => w.write_all(b"\\t")?,
            c if (c as u32) < 0x20 => {
                write!(w, "\\u{:04x}", c as u32)?;
            }
            c => {
                let enc = c.encode_utf8(&mut buf);
                w.write_all(enc.as_bytes())?;
            }
        }
    }
    w.write_all(b"\"")
}

fn write_indent<W: Write>(w: &mut W, depth: usize) -> io::Result<()> {
    w.write_all(b"\n")?;
    for _ in 0..depth {
        w.write_all(b"  ")?;
    }
    Ok(())
}

fn escape_pointer(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}

fn unescape_pointer(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '~' {
            match chars.next() {
                Some('0') => out.push('~'),
                Some('1') => out.push('/'),
                Some(other) => {
                    out.push('~');
                    out.push(other);
                }
                None => out.push('~'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn contains_text(hay: &str, job: &SearchJob) -> bool {
    if job.case_sensitive {
        return hay.contains(&job.needle);
    }
    if job.ascii_fold && hay.is_ascii() {
        return contains_ascii_ignore(hay.as_bytes(), job.needle.as_bytes());
    }
    let lower = hay.to_lowercase();
    lower.contains(&job.needle_lower)
}

fn contains_ascii_ignore(hay: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > hay.len() {
        return false;
    }
    let last = hay.len() - needle.len();
    'outer: for i in 0..=last {
        for (j, &nb) in needle.iter().enumerate() {
            if hay[i + j].to_ascii_lowercase() != nb.to_ascii_lowercase() {
                continue 'outer;
            }
        }
        return true;
    }
    false
}

pub fn truncate_preview(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut n = 0usize;
    for ch in s.chars() {
        if n >= max_chars {
            out.push('…');
            break;
        }
        if ch == '\n' {
            out.push_str("\\n");
        } else if ch == '\r' {
            out.push_str("\\r");
        } else if ch == '\t' {
            out.push_str("\\t");
        } else {
            out.push(ch);
        }
        n += 1;
    }
    out
}

pub fn fmt_u64(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::new();
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

pub fn fmt_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// In-memory demo document: an array of `{id, name, active}` objects.
/// Containers start collapsed except the root, so opening a million rows
/// does not build a million widgets.
pub fn demo_document(n: u32) -> Document {
    let mut doc = Document::new();
    let root = doc.alloc(Kind::Array, NIL, None);
    doc.root = root;
    let id_key = doc.intern("id");
    let name_key = doc.intern("name");
    let active_key = doc.intern("active");
    doc.nodes.reserve(1 + n as usize * 4);
    doc.containers.reserve(1 + n as usize);
    doc.child_pool.reserve(n as usize * 4);
    let mut root_children = Vec::with_capacity(n as usize);
    for i in 0..n {
        let obj = doc.alloc(Kind::Object, root, None);
        let idn = doc.alloc(Kind::Number, obj, Some(id_key));
        let num = doc.intern_owned(i.to_string());
        doc.set_value_id(idn, num);
        let name = doc.alloc(Kind::String, obj, Some(name_key));
        let text = doc.intern_owned(format!("item-{i}"));
        doc.set_value_id(name, text);
        let active = doc.alloc(Kind::Bool, obj, Some(active_key));
        doc.set_bool_value(active, i % 2 == 0);
        doc.set_parsed_children(obj, &[idn, name, active]);
        root_children.push(obj);
    }
    doc.set_parsed_children(root, &root_children);
    drop(root_children);
    doc.max_depth = 2;
    doc.finish_load(SourceKind::Json);
    doc
}

/// Blank editable document with an empty root object `{}`.
pub fn empty_document() -> Document {
    let mut doc = Document::new();
    let root = doc.alloc(Kind::Object, NIL, None);
    doc.root = root;
    doc.max_depth = 0;
    doc.finish_load(SourceKind::Json);
    doc
}

/// Curated sample document for quick exploration and editing.
pub fn sample_document() -> Document {
    let mut doc = Document::new();
    let root = doc.alloc(Kind::Object, NIL, None);
    doc.root = root;

    let name_k = doc.intern("name");
    let name_n = doc.alloc(Kind::String, root, Some(name_k));
    let name_v = doc.intern("JSON Arbor");
    doc.set_value_id(name_n, name_v);

    let ver_k = doc.intern("version");
    let ver_n = doc.alloc(Kind::String, root, Some(ver_k));
    let ver_v = doc.intern("1.0.0");
    doc.set_value_id(ver_n, ver_v);

    let active_k = doc.intern("editable");
    let active_n = doc.alloc(Kind::Bool, root, Some(active_k));
    doc.set_bool_value(active_n, true);

    let count_k = doc.intern("maxNodes");
    let count_n = doc.alloc(Kind::Number, root, Some(count_k));
    let count_v = doc.intern("2000000");
    doc.set_value_id(count_n, count_v);

    let tags_k = doc.intern("features");
    let tags_n = doc.alloc(Kind::Array, root, Some(tags_k));
    let mut tag_items = Vec::with_capacity(4);
    for tag in ["tree-view", "split-editor", "syntax-highlight", "undo-redo"] {
        let item = doc.alloc(Kind::String, tags_n, None);
        let tv = doc.intern(tag);
        doc.set_value_id(item, tv);
        tag_items.push(item);
    }
    doc.set_parsed_children(tags_n, &tag_items);
    doc.nodes[tags_n as usize].set_collapsed(false);

    let meta_k = doc.intern("workspace");
    let meta_n = doc.alloc(Kind::Object, root, Some(meta_k));

    let theme_k = doc.intern("theme");
    let theme_n = doc.alloc(Kind::String, meta_n, Some(theme_k));
    let theme_v = doc.intern("dark");
    doc.set_value_id(theme_n, theme_v);

    let indent_k = doc.intern("indentSpaces");
    let indent_n = doc.alloc(Kind::Number, meta_n, Some(indent_k));
    let indent_v = doc.intern("2");
    doc.set_value_id(indent_n, indent_v);

    let note_k = doc.intern("note");
    let note_n = doc.alloc(Kind::Null, meta_n, Some(note_k));

    doc.set_parsed_children(meta_n, &[theme_n, indent_n, note_n]);
    doc.nodes[meta_n as usize].set_collapsed(false);

    doc.set_parsed_children(root, &[name_n, ver_n, active_n, count_n, tags_n, meta_n]);
    doc.nodes[root as usize].set_collapsed(false);

    doc.max_depth = 2;
    doc.source = SourceKind::Json;
    doc.recompute_postorder();
    doc.shrink_after_load();
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_tokens_reuse_the_parser_buffer_and_are_released_on_rollback() {
        let mut doc = Document::new();
        let first = doc.intern("before");
        let checkpoint = doc.checkpoint();
        let mut buffer = "材".repeat(OWNED_TOKEN_MIN_BYTES);
        let token_ptr = buffer.as_ptr();
        let large = doc.intern_buffer(&mut buffer);
        let empty = doc.intern("");
        assert!(buffer.is_empty());
        assert!(doc.has_non_ascii);
        assert_eq!(doc.str(large).as_ptr(), token_ptr);
        assert_eq!(doc.str(empty), "");
        doc.rollback(checkpoint);
        assert_eq!(doc.str(first), "before");
        assert!(doc.strings.large.is_empty());
        assert_eq!(doc.intern(""), large);
        assert_eq!(doc.str(large), "");
    }

    #[test]
    fn bounded_json_checks_serialized_bytes() {
        let doc = crate::parser::parse_one(br#"{"key":"a\nb"}"#, None)
            .unwrap()
            .doc;
        let pretty = doc.to_pretty_string(doc.root);
        assert_eq!(doc.to_bounded_json(doc.root, true, pretty.len() - 1), None);
        assert_eq!(
            doc.to_bounded_json(doc.root, true, pretty.len()),
            Some(pretty)
        );
    }

    #[test]
    fn node_and_container_sizes_are_compact() {
        assert!(std::mem::size_of::<Node>() <= 20);
        assert!(std::mem::size_of::<ContainerMeta>() <= 16);
    }

    #[test]
    fn sample_and_empty_documents_have_valid_visible_rows() {
        let empty = empty_document();
        assert_eq!(empty.visible_rows(), 1);
        assert_eq!(empty.to_compact_string(empty.root), "{}");

        let sample = sample_document();
        assert!(sample.visible_rows() > 1);
        let pretty = sample.to_pretty_string(sample.root);
        assert!(pretty.contains("{\n"));
        assert!(pretty.contains("\"JSON Arbor\""));
    }

    #[test]
    fn insert_child_with_value_and_undo() {
        let mut doc = empty_document();
        let child = crate::parser::parse_value_into(&mut doc, br#"{"x":42}"#).unwrap();
        let (attached, tx, undo) = doc
            .insert_child_with_value(doc.root, None, Some("meta"), child)
            .unwrap();
        doc.apply_transaction(&tx);
        assert_eq!(doc.key_str(attached), Some("meta"));
        assert_eq!(doc.to_compact_string(doc.root), r#"{"meta":{"x":42}}"#);
        doc.apply_transaction(&undo);
        assert_eq!(doc.to_compact_string(doc.root), "{}");
    }
}
