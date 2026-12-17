use crate::{
    core::PollinationCore, message::CoreMessage, node_info::NodeInfo, origin_hash::OriginHash,
    transpositions::TranspositionMap,
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashSet},
    fmt::Debug,
    mem,
};
use tracing::{debug, info, warn};
use treeclocks::{EventTree, IdTree};
use uuid::Uuid;

//pub type TranspositionMap = BTreeMap<OriginHash, (OriginHash, IdTree, u64)>;

#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PollinationNode<A> {
    own_info: NodeInfo<A>,
    id: (OriginHash, IdTree),
    cores: BTreeMap<OriginHash, PollinationCore<A>>,
    transpositions: TranspositionMap,
    reincarnation_count: u64,

    // TODO: Is this necessary?
    pub sent_join_req: bool,
}

impl<A> PollinationNode<A>
where
    A: Clone + for<'a> Deserialize<'a> + Serialize + Debug + PartialEq,
{
    pub fn new(uuid: Uuid, addr: A) -> Self {
        let own_info = NodeInfo::new(uuid, addr);
        let core = PollinationCore::new(own_info.clone());
        let origin = core.origin_hash();
        let mut cores = BTreeMap::new();
        cores.insert(origin, core);
        Self {
            own_info,
            id: (origin, IdTree::One),
            cores,
            transpositions: TranspositionMap::new(),
            reincarnation_count: 0,
            sent_join_req: false,
        }
    }

    fn reincarnate(&mut self) {
        warn!("Reincarnating {}", self.reincarnation_count);
        self.reincarnation_count += 1;
        let mut core = PollinationCore::new(self.own_info.clone());
        core.override_origin_hash(OriginHash::from_uuid_with_offset(
            self.uuid(),
            self.reincarnation_count,
        ));

        let origin = core.origin_hash();
        self.cores.insert(origin, core);
        self.id = (origin, IdTree::One);
    }

    pub fn addr(&self) -> &A {
        &self.own_info.addr
    }

    pub fn uuid(&self) -> Uuid {
        self.own_info.uuid
    }

    pub fn own_info(&self) -> &NodeInfo<A> {
        &self.own_info
    }

    pub fn origin_hash(&self) -> OriginHash {
        self.id.0
    }

    pub fn id(&self) -> &IdTree {
        &self.id.1
    }

    pub fn cores(&self) -> impl Iterator<Item = (&OriginHash, &PollinationCore<A>)> {
        self.cores.iter()
    }

    pub fn transpositions(&self) -> &TranspositionMap {
        &self.transpositions
    }

    #[tracing::instrument(skip_all, fields(addr=?self.addr()))]
    pub fn heartbeat_message(&mut self) -> NodeMessage<A> {
        let core_msgs = self.cores.values().map(|c| c.heartbeat_message()).collect();

        NodeMessage {
            uuid: self.uuid(),
            addr: self.addr().clone(),
            origin_hash: self.origin_hash(),
            core_msgs,
            req_join: None,
            transpositions: TranspositionMap::new(),
        }
    }

    #[tracing::instrument(skip_all, fields(addr=?self.addr()))]
    pub fn handle_message(&mut self, mut message: NodeMessage<A>) -> Option<NodeMessage<A>> {
        // 1. Merge Patch
        self.merge_patches(&mut message.core_msgs);

        // 2. Pre-Apply Transpositions to force largest graph to evaluate if origin should
        //    change if leader
        // TODO: I think this step is unnecessary if you follow the graph for uniqueness to
        // determine if origin should change if leader
        self.transpositions_sync(Some(&message.transpositions));

        // 3. If Leader: Create transposition for self?
        self.maybe_create_transposition_if_leader();

        // 4. Apply Transpositions after (update our leader selection)
        self.transpositions_sync(None);

        // 5. Recycle
        self.recycle();

        // 6. If Leader: Is there a better origin? else add peer if requested
        let mut origin_better = None;
        if let Some(origin) = self.find_better_origin()
            && self.is_own_origin()
        {
            // 6a. Better origin out there, try to join iff peer is of origin
            if message.origin_hash == origin {
                origin_better = Some(origin);
            }
        } else {
            // 6b. Add Peer if there isn't better
            self.add_peer_if_req(&message);
        }

        // 7. Calculate Diff
        let (core_msgs, all_matched) = self.diff_patches(&message);
        let transpositions = self.diff_transpositions(&message);

        // 8. Send message back
        if !all_matched || !transpositions.is_empty() || origin_better.is_some() {
            Some(NodeMessage {
                uuid: self.uuid(),
                addr: self.addr().clone(),
                origin_hash: self.origin_hash(),
                core_msgs,
                req_join: origin_better,
                transpositions,
            })
        } else {
            None
        }
    }

    fn merge_patches(&mut self, patches: &mut [CoreMessage<A>]) {
        for patch in patches.iter() {
            debug!("Attempting to apply update from {:?}", patch.origin_hash);
            let patched_core = self.get_or_default_core_mut(patch.origin_hash);
            if let Some(patch) = &patch.patch {
                let (added, removed) = patched_core.core_map_mut().apply(patch.clone());
                debug!("added={added:?} removed={removed:?}");
            } else {
                debug!("No patch in message");
            }
        }
    }

    // TODO: efficiency
    fn maybe_create_transposition_if_leader(&mut self) -> Option<()> {
        if !self.is_own_origin() {
            return None;
        }

        let mut best = (self.origin_hash(), self.get_own_core().unique_count());

        let (new_origin, _) = self
            .cores()
            .filter(|(origin, core)| core.get_peer(self.uuid()).is_some())
            .fold(best, |best, (origin, core)| {
                let uc = core.unique_count();
                match best.1.cmp(&uc) {
                    Ordering::Less => (*origin, uc),
                    Ordering::Greater => best,
                    Ordering::Equal => {
                        if *origin > best.0 {
                            (*origin, uc)
                        } else {
                            best
                        }
                    }
                }
            });

        if new_origin == self.origin_hash() {
            return None;
        }

        info!(
            "Creating transposition: {:?} to {:?}",
            self.origin_hash(),
            new_origin
        );
        assert_ne!(new_origin, self.origin_hash());
        self.reincarnation_count += 1;

        let new_core = self.get_core(&new_origin).unwrap();
        let (new_id, _) = new_core.get_peer(self.uuid()).unwrap();

        let max_ts = new_core.timestamp().get_max(&new_id).unwrap();
        let None = self
            .transpositions
            .insert(self.origin_hash(), (new_origin, new_id.clone(), max_ts))
        else {
            panic!("Double transposition");
        };

        Some(())
    }

    // TODO: Efficiency
    fn transpositions_sync(&mut self, transpositions: Option<&TranspositionMap>) {
        if let Some(transpositions) = transpositions {
            self.transpositions.union(&transpositions);
        }

        let mut to_remove = vec![];
        let mut patches = vec![];
        for (origin, core) in self.cores() {
            if let Some(val) = self.transpositions().get_follow(origin) {
                to_remove.push(*origin);
                let Some(mut patch) = core.full_patch() else {
                    continue;
                };
                patch.transpose(&val.1, val.2);
                patches.push((val.0, patch));
            }
        }

        let mut own_removed = false;
        for origin in to_remove.drain(..) {
            assert!(self.cores.remove(&origin).is_some());
            if origin == self.origin_hash() {
                own_removed = true;
            }
        }

        for (origin, patch) in patches.drain(..) {
            let core = self.get_or_default_core_mut(origin);
            core.core_map_mut().apply(patch);
        }

        if own_removed {
            let (origin, id, _) = self
                .transpositions()
                .get_follow(&self.origin_hash())
                .unwrap();
            self.id.0 = origin;
            self.id.1 = self.id.1.transpose(&id);
        }
    }

    fn add_peer_if_req(&mut self, message: &NodeMessage<A>) {
        debug!(
            "Checking if peer requested addition, {:?}",
            message.req_join
        );
        if let Some(origin) = message.req_join
            && origin == self.origin_hash()
        {
            debug!("Peer requested!");
            let own_core = self.get_own_core();
            if own_core.get_peer(message.uuid).is_none() {
                self.split_id_for_peer(message.uuid, message.addr.clone());
            }
        }
    }

    // TODO: Use membership_hash
    fn diff_patches(&self, message: &NodeMessage<A>) -> (Vec<CoreMessage<A>>, bool) {
        let mut all_match = true;
        let mut res = vec![];
        let mut unseen = self.cores().map(|(o, _)| o).collect::<HashSet<_>>();
        for patch in message
            .core_msgs
            .iter()
            .filter(|p| !self.transpositions.contains_key(&p.origin_hash))
        {
            unseen.remove(&patch.origin_hash);
            let core = self.get_core(&patch.origin_hash).unwrap();
            let msg = core.update_message(&patch.timestamp);
            if msg.patch.is_some() {
                all_match = false;
            }
            res.push(msg);
        }

        for origin_hash in unseen.iter() {
            all_match = false;
            let core = self.get_core(origin_hash).unwrap();
            let msg = core.heartbeat_message();
            res.push(msg);
        }

        (res, all_match)
    }

    fn diff_transpositions(&self, message: &NodeMessage<A>) -> TranspositionMap {
        let mut out = TranspositionMap::new();
        for msg in message.core_msgs.iter() {
            let origin = msg.origin_hash;
            if let Some(val) = self.transpositions.get_raw(&origin) {
                out.insert(origin, val);
            }
        }

        out
    }

    fn find_better_origin(&mut self) -> Option<OriginHash> {
        if self.cores.len() == 1 || self.sent_join_req {
            return None;
        }

        let own_core = self.cores.get(&self.id.0).expect("Own core");
        let max_core = self
            .cores
            .values()
            .max_by_key(|x| x.unique_count())
            .unwrap();

        let res = match own_core.unique_count().cmp(&max_core.unique_count()) {
            Ordering::Equal => match own_core.origin_hash().cmp(&max_core.origin_hash()) {
                Ordering::Equal => {
                    if own_core.membership_hash() >= max_core.membership_hash() {
                        None
                    } else {
                        Some(max_core.origin_hash())
                    }
                }
                Ordering::Less => Some(max_core.origin_hash()),
                Ordering::Greater => None,
            },
            Ordering::Less => Some(max_core.origin_hash()),
            Ordering::Greater => None,
        };

        // Super gross
        if res.is_some() {
            self.sent_join_req = true;
        }

        res
    }

    pub fn is_own_origin(&self) -> bool {
        // TODO: Its gross having to account for reincarnation here
        self.origin_hash()
            == OriginHash::from_uuid_with_offset(self.uuid(), self.reincarnation_count)
    }

    fn split_id_for_peer(&mut self, peer: Uuid, addr: A) {
        let own_id = self.id().clone();
        let own_core = self.get_own_core_mut();
        let new_id = own_core.add_peers(&own_id, vec![NodeInfo::new(peer, addr)]);
        self.id.1 = new_id;
        self.increment();
    }

    /*
    fn merge_origin_into_self(
        &mut self,
        uuid: Uuid,
        peer_ts: &EventTree,
    ) -> Option<CoreMessage<A>> {
        // TODO: This is horribly inefficient
        let (_peer_origin, peer_core) = self
            .cores
            .iter()
            .find(|(_origin, core)| core.get_peer(uuid).is_some())?;
        let patch = peer_core.core_map().diff(&EventTree::new()).unwrap();

        let id = self.id().clone();
        let new_id = self.get_own_core_mut().add_peers_from_patch(&id, patch)?;
        self.id.1 = new_id;
        self.increment();

        info!("Adding peers");
        Some(self.get_own_core().update_message(peer_ts))
    }
    */

    pub fn get_own_core_safe(&self) -> Option<&PollinationCore<A>> {
        self.cores.get(&self.origin_hash())
    }

    pub fn get_own_core(&self) -> &PollinationCore<A> {
        self.cores.get(&self.origin_hash()).unwrap()
    }

    pub fn get_own_core_mut(&mut self) -> &mut PollinationCore<A> {
        self.cores.get_mut(&self.origin_hash()).unwrap()
    }

    pub fn get_core(&self, origin: &OriginHash) -> Option<&PollinationCore<A>> {
        self.cores.get(&origin)
    }

    pub fn get_or_default_core(&mut self, origin: OriginHash) -> &PollinationCore<A> {
        let entry = self.cores.entry(origin);
        entry.or_insert(PollinationCore::empty(origin))
    }

    pub fn get_or_default_core_mut(&mut self, origin: OriginHash) -> &mut PollinationCore<A> {
        let entry = self.cores.entry(origin);
        entry.or_insert(PollinationCore::empty(origin))
    }

    pub fn increment(&mut self) {
        let id = self.id().clone();
        let own_info = self.own_info.clone();
        let core = self.get_own_core_mut();
        let removals = core.insert(id, own_info);
        //assert_eq!(removals.len(), 1);
    }

    pub fn recycle(&mut self) {
        let own_id = self.id().clone();
        let uuid = self.uuid();
        let own_core = self.get_own_core_mut();
        if let Some(new_id) = own_core.recycle(uuid, &own_id) {
            self.id.1 = new_id;
            self.increment();
        }
    }
}

impl<A: std::fmt::Debug> std::fmt::Display for PollinationNode<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::result::Result<(), std::fmt::Error> {
        let cores = self
            .cores
            .iter()
            .map(|(origin, core)| format!("{origin:?} => {core}"))
            .collect::<Vec<_>>();

        let cores = cores.join(", ");
        write!(
            f,
            r#"
            OwnInfo={}
            Id=({:?}, {})
            cores={cores}
            transpositions={}
            reincarnation_count={}
            sent_join_req={}
            "#,
            self.own_info,
            &self.id.0,
            &self.id.1,
            &self.transpositions,
            &self.reincarnation_count,
            &self.sent_join_req
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NodeMessage<A> {
    pub uuid: Uuid,
    pub addr: A,
    pub origin_hash: OriginHash,
    // TODO: This makes more sense as a hashmap
    pub core_msgs: Vec<CoreMessage<A>>,
    pub req_join: Option<OriginHash>,
    pub transpositions: TranspositionMap,
}

impl<A: std::fmt::Debug> std::fmt::Display for NodeMessage<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::result::Result<(), std::fmt::Error> {
        let msgs = self
            .core_msgs
            .iter()
            .map(|msg| format!("{msg}"))
            .collect::<Vec<_>>();

        let msgs = msgs.join(", ");
        write!(
            f,
            r#"
            uuid={}
            addr={:?},
            origin_hash={:?},
            core_msgs={msgs}
            req_join={:?}
            transpositions={}
            "#,
            &self.uuid, &self.addr, &self.origin_hash, &self.req_join, &self.transpositions,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use insta::assert_snapshot;
    use tracing_test::traced_test;
    use treeclocks::IdTree;
    use uuid::uuid;

    #[test]
    #[traced_test]
    fn basic_node_test_0() {
        let mut n0 = PollinationNode::new(uuid!("6008eb2a-7387-41d6-976d-6c66904d19c6"), 0);
        let mut n1 = PollinationNode::new(uuid!("eb06c0df-c501-4800-852e-a9f619cd8163"), 1);

        assert_snapshot!(n0); // 1
        assert_snapshot!(n1); // 2

        /* Initial Heartbeat to kick off the exchange */
        n0.increment();
        let msg = n0.heartbeat_message();
        assert_snapshot!(n0);  // 3
        assert_snapshot!(msg); // 4

        /* Receives a new Origin, adds it to state and responds */
        let msg = n1.handle_message(msg).unwrap();
        assert_snapshot!(n1);  // 5
        assert_snapshot!(msg); // 6


        /* Receives a new Origin, sends patch */
        let msg = n0.handle_message(msg).unwrap();
        assert_snapshot!(n0);  // 7
        assert_snapshot!(msg); // 8

        /* Receives patch, sends patch */
        let msg = n1.handle_message(msg).unwrap();
        assert_snapshot!(n1);  // 9
        assert_snapshot!(msg); // 10

        /* Requests to join */
        let msg = n0.handle_message(msg).unwrap();
        assert_snapshot!(n0);  // 11
        assert_snapshot!(msg); // 12

        /* Req to join received; sends patch w/ join */
        let msg = n1.handle_message(msg).unwrap();
        assert_snapshot!(n1);  // 13
        assert_snapshot!(msg); // 14

        /* Creates transpositions; joins; sends transposition */
        let msg = n0.handle_message(msg).unwrap();
        assert_snapshot!(n0);  // 15
        assert_snapshot!(msg); // 16

        /* Fin. */
        assert!(n1.handle_message(msg).is_none());
        assert_snapshot!(n1);  // 17
    }
}
