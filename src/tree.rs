//! Folder tree built from an archive's flat list of entries.

use crate::archive::Entry;
use chrono::NaiveDateTime;
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub packed: Option<u64>,
    pub modified: Option<NaiveDateTime>,
    pub crc: Option<u32>,
    pub encrypted: bool,
    pub children: Vec<usize>,
    pub parent: usize,
    /// Files below this node (1 for a file).
    pub files: u64,
}

pub struct Tree {
    pub nodes: Vec<Node>,
    index: HashMap<String, usize>,
}

impl Tree {
    pub fn build(entries: &[Entry]) -> Tree {
        let mut t = Tree {
            nodes: vec![Node {
                name: String::new(),
                path: String::new(),
                is_dir: true,
                size: 0,
                packed: Some(0),
                modified: None,
                crc: None,
                encrypted: false,
                children: Vec::new(),
                parent: 0,
                files: 0,
            }],
            index: HashMap::with_capacity(entries.len() * 2),
        };
        t.index.insert(String::new(), 0);
        for e in entries {
            if e.path.is_empty() {
                continue;
            }
            let parent = t.ensure_dir(parent_of(&e.path));
            if e.is_dir {
                let id = t.ensure_dir(&e.path);
                if e.modified.is_some() {
                    t.nodes[id].modified = e.modified;
                }
                continue;
            }
            // A file entry may repeat (e.g. appended zips); keep the last one.
            if let Some(&id) = t.index.get(&e.path) {
                let n = &mut t.nodes[id];
                n.size = e.size;
                n.packed = e.packed;
                n.modified = e.modified;
                n.crc = e.crc;
                continue;
            }
            let id = t.nodes.len();
            t.nodes.push(Node {
                name: name_of(&e.path).to_string(),
                path: e.path.clone(),
                is_dir: false,
                size: e.size,
                packed: e.packed,
                modified: e.modified,
                crc: e.crc,
                encrypted: e.encrypted,
                children: Vec::new(),
                parent,
                files: 1,
            });
            t.nodes[parent].children.push(id);
            t.index.insert(e.path.clone(), id);
        }
        // Children are always created after their parent, so one backwards pass
        // adds every subtree's totals into its folder.
        for i in (1..t.nodes.len()).rev() {
            let (size, packed, files, parent) = {
                let n = &t.nodes[i];
                (n.size, n.packed, n.files, n.parent)
            };
            let p = &mut t.nodes[parent];
            p.size += size;
            p.files += files;
            p.packed = match (p.packed, packed) {
                (Some(a), Some(b)) => Some(a + b),
                _ => None,
            };
        }
        t
    }

    fn ensure_dir(&mut self, path: &str) -> usize {
        if let Some(&id) = self.index.get(path) {
            return id;
        }
        let parent = self.ensure_dir(parent_of(path));
        let id = self.nodes.len();
        self.nodes.push(Node {
            name: name_of(path).to_string(),
            path: path.to_string(),
            is_dir: true,
            size: 0,
            packed: Some(0),
            modified: None,
            crc: None,
            encrypted: false,
            children: Vec::new(),
            parent,
            files: 0,
        });
        self.nodes[parent].children.push(id);
        self.index.insert(path.to_string(), id);
        id
    }

    pub fn find(&self, path: &str) -> Option<usize> {
        self.index.get(path).copied()
    }

    pub fn dir_count(&self) -> usize {
        self.nodes.iter().skip(1).filter(|n| n.is_dir).count()
    }
}

pub fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map(|(a, _)| a).unwrap_or("")
}

pub fn name_of(path: &str) -> &str {
    path.rsplit_once('/').map(|(_, b)| b).unwrap_or(path)
}
