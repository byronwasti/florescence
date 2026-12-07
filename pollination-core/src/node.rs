use crate::{
    core::PollinationCore,
    membership_hash::MembershipHash,
    message::CoreMessage,
    node_info::{NodeInfo, NodeStatus},
    origin_hash::OriginHash,
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{HashMap as StdHashMap, HashSet},
    fmt::Debug,
    hash::{BuildHasherDefault, DefaultHasher},
};
use tracing::warn;
use treeclocks::{EventTree, IdTree};
use uuid::Uuid;

type HashMap<K, V> = StdHashMap<K, V, BuildHasherDefault<DefaultHasher>>;

pub struct PollinationNode<A> {
    own_info: NodeInfo<A>,
    id: (OriginHash, IdTree),
    cores: HashMap<OriginHash, PollinationCore<A>>,
    dead_origins: HashSet<OriginHash>,
    reincarnation_count: u64,
}

impl<A> PollinationNode<A>
where
    A: Clone + for<'a> Deserialize<'a> + Serialize + Debug + PartialEq,
{
    pub fn new(uuid: Uuid, addr: A) -> Self {
        let own_info = NodeInfo::new(uuid, addr);
        let core = PollinationCore::new(own_info.clone());
        let origin = core.origin_hash();
        let mut cores = HashMap::default();
        cores.insert(origin, core);
        Self {
            own_info,
            id: (origin, IdTree::One),
            cores,
            dead_origins: HashSet::new(),
            reincarnation_count: 0,
        }
    }

    fn reincarnate(&mut self) {
        let mut core = PollinationCore::new(self.own_info.clone());
        core.override_origin_hash(OriginHash::from_u64(
            core.origin_hash().u64() + self.reincarnation_count,
        ));

        let origin = core.origin_hash();
        self.cores.insert(origin, core);
        self.id = (origin, IdTree::One);
        self.reincarnation_count += 1;
    }

    pub fn uuid(&self) -> Uuid {
        self.own_info.uuid
    }

    pub fn origin_hash(&self) -> OriginHash {
        self.id.0
    }

    pub fn id(&self) -> &IdTree {
        &self.id.1
    }

    pub fn handle_message(&mut self, mut message: NodeMessage<A>) -> Option<NodeMessage<A>> {
        // 0. Track origin; this is gross and should be removed
        // TODO: Once this is a hashmap this grossness will go away
        let peer_ts_for_origin = message
            .core_msgs
            .iter()
            .find(|c| c.origin_hash == self.id.0)
            .map(|c| c.timestamp.clone());

        // 1. Sync state
        let mut responses = vec![];
        let mut dead_origins = HashSet::new();
        for core_msg in message.core_msgs.drain(..) {
            let origin_hash = core_msg.origin_hash;
            if self.dead_origins.contains(&origin_hash) {
                dead_origins.insert(origin_hash);
            }

            if let Some(core) = self.cores.get_mut(&origin_hash) {
                let res = core.handle_message(core_msg);
                if let Some(res) = res {
                    responses.push(res);
                }
            } else {
                let core = PollinationCore::from_msg(core_msg)?;
                self.cores.insert(origin_hash, core);
            }
        }

        // 1b. Sync death
        self.sync_death(&message.dead_origins);

        // 1c. Find better origin
        self.use_best_origin();

        // 1d. Deal with death
        if self.dead_origins.contains(&self.id.0) {
            warn!("Reincarnating");
            self.reincarnate();
        }

        // 2. Check if is there is a better origin if this is our own origin
        let better_origin = if self.is_own_origin() {
            self.find_better_origin()
        } else {
            None
        };

        // 3. Add peer if they've requested
        if let Some(origin) = message.req_join
            && origin == self.id.0
        {
            if let Some(msg) = self.add_peers(
                message.uuid,
                &peer_ts_for_origin.unwrap_or_else(|| EventTree::new()),
            ) {
                // TODO: Dedupe messages
                responses.push(msg);
            }
        }

        // 4. Send if we have any update
        if !dead_origins.is_empty() || better_origin.is_some() || !responses.is_empty() {
            Some(NodeMessage {
                uuid: self.uuid(),
                core_msgs: responses,
                req_join: better_origin,
                dead_origins,
            })
        } else {
            None
        }
    }

    fn find_better_origin(&self) -> Option<OriginHash> {
        if self.cores.len() == 1 {
            return None;
        }

        let own_core = self.cores.get(&self.id.0).expect("Own core");
        let max_core = self
            .cores
            .values()
            .max_by_key(|x| x.unique_count())
            .unwrap();

        match own_core.unique_count().cmp(&max_core.unique_count()) {
            Ordering::Equal => {
                if own_core.membership_hash() >= max_core.membership_hash() {
                    None
                } else {
                    Some(max_core.origin_hash())
                }
            }
            Ordering::Less => Some(max_core.origin_hash()),
            Ordering::Greater => None,
        }
    }

    fn use_best_origin(&mut self) {
        let new_core = self
            .cores
            .iter()
            .filter(|(_, c)| {
                c.get_peer(self.uuid()).is_some()
                    && c.unique_count() > self.get_own_core().unique_count()
            })
            .max_by_key(|(_, c)| c.unique_count());

        if let Some((new_origin, new_core)) = new_core {
            assert!(*new_origin != self.origin_hash());
            let (new_id, _) = new_core.get_peer(self.uuid()).unwrap();

            if self.is_own_origin() {
                self.dead_origins.insert(self.origin_hash());
            }

            // TODO: Ideally transfer all peers that aren't present

            self.id = (*new_origin, new_id);
            self.increment();
        }
    }

    fn is_own_origin(&self) -> bool {
        self.origin_hash() == OriginHash::from_uuid(self.uuid())
    }

    fn add_peers(&mut self, uuid: Uuid, peer_ts: &EventTree) -> Option<CoreMessage<A>> {
        // TODO: This is horribly inefficient
        let (peer_origin, peer_core) = self
            .cores
            .iter()
            .find(|(origin, core)| core.get_peer(uuid).is_some())?;
        let patch = peer_core.core_map().diff(&EventTree::new()).unwrap();

        let id = self.id().clone();
        let new_id = self.get_own_core_mut().add_peers_from_patch(&id, patch)?;
        self.id.1 = new_id;
        self.increment();

        Some(self.get_own_core().update_message(peer_ts))
    }

    fn get_own_core(&self) -> &PollinationCore<A> {
        self.cores.get(&self.origin_hash()).unwrap()
    }

    fn get_own_core_mut(&mut self) -> &mut PollinationCore<A> {
        self.cores.get_mut(&self.origin_hash()).unwrap()
    }

    fn increment(&mut self) {
        let id = self.id().clone();
        let own_info = self.own_info.clone();
        let core = self.get_own_core_mut();
        let removals = core.insert(id, own_info);
        assert_eq!(removals.len(), 1);
    }

    fn sync_death(&mut self, peer_dead: &HashSet<OriginHash>) {
        // TODO: Efficiency
        self.dead_origins = self.dead_origins.union(peer_dead).cloned().collect();
        let mut to_remove: Vec<OriginHash> = self
            .cores
            .iter()
            .filter_map(|(origin, _)| {
                if self.dead_origins.contains(&origin) {
                    Some(*origin)
                } else {
                    None
                }
            })
            .collect();
        for to_remove in to_remove.drain(..) {
            self.cores.remove(&to_remove);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct NodeMessage<A> {
    pub uuid: Uuid,
    // TODO: This makes more sense as a hashmap
    pub core_msgs: Vec<CoreMessage<A>>,
    pub req_join: Option<OriginHash>,
    pub dead_origins: HashSet<OriginHash>,
}
