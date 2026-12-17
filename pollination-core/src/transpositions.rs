use crate::OriginHash;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use treeclocks::IdTree;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TranspositionMap {
    inner: BTreeMap<OriginHash, (OriginHash, IdTree, u64)>,
}

impl TranspositionMap {
    pub fn new() -> Self {
        Self {
            inner: BTreeMap::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn contains_key(&self, origin: &OriginHash) -> bool {
        self.inner.contains_key(origin)
    }

    pub fn insert(
        &mut self,
        origin_hash: OriginHash,
        val: (OriginHash, IdTree, u64),
    ) -> Option<(OriginHash, IdTree, u64)> {
        let prev_val = self.inner.insert(origin_hash, val.clone())?;
        assert_eq!(prev_val, val.clone());
        Some(prev_val)
    }

    pub fn union(&mut self, other: &Self) {
        for (origin, val) in other.inner.iter() {
            self.insert(*origin, val.clone());
        }
    }

    /*
    pub fn diff(&self, other: &Self) -> Self {
        // TODO: This should be better. Tricky part is following the graph (you want to send the full
        // path; though is that even necessary?)
        let inner = self.inner
            .iter()
            .filter_map(|val| {
                if !other.inner.contains_key(&val.0) {
                    Some((*val.0, (val.1.0, val.1.1.clone(), val.1.2)))
                } else {
                    None
                }
            }).collect();

        Self {
            inner,
        }
    }
    */

    pub fn get_raw(&self, origin: &OriginHash) -> Option<(OriginHash, IdTree, u64)> {
        Some(self.inner.get(&origin)?.clone())
    }

    pub fn get_follow(&self, origin: &OriginHash) -> Option<(OriginHash, IdTree, u64)> {
        let (mut origin_to, mut id, mut lift) = self.inner.get(&origin)?.clone();

        while let Some((origin_f, id_f, lift_f)) = self.inner.get(&origin_to) {
            if origin_f == origin {
                // TODO: This is actually resolvable; choose the highest origin in the loop
                panic!("Loop detected in transpositions");
            }
            origin_to = *origin_f;
            id = id.transpose(&id_f);
            lift += lift_f;
        }

        Some((origin_to, id, lift))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&OriginHash, &(OriginHash, IdTree, u64))> {
        self.inner.iter()
    }
}

impl std::fmt::Display for TranspositionMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::result::Result<(), std::fmt::Error> {
        let map = self
            .inner
            .iter()
            .map(|(origin, (to, id, lift))| format!("{origin:?} => ({to:?}, {id}, {lift})"))
            .collect::<Vec<_>>();
        let map = map.join(", ");
        write!(f, "{map}")
    }
}
