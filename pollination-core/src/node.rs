use crate::{
    core::PollinationCore, message::CoreMessage, node_info::NodeInfo, origin_hash::OriginHash,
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

pub type TranspositionMap = BTreeMap<OriginHash, (OriginHash, IdTree, u64)>;

#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PollinationNode<A> {
    own_info: NodeInfo<A>,
    id: (OriginHash, IdTree),
    cores: BTreeMap<OriginHash, PollinationCore<A>>,
    transpositions: TranspositionMap,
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
        let mut cores = BTreeMap::new();
        cores.insert(origin, core);
        Self {
            own_info,
            id: (origin, IdTree::One),
            cores,
            transpositions: BTreeMap::new(),
            reincarnation_count: 0,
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
            transpositions: BTreeMap::new(),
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
        let core_msgs = self.diff_patches(&message);
        let transpositions = self.diff_transpositions(&message);

        // 8. Send message back
        if !core_msgs.is_empty() || !transpositions.is_empty() || origin_better.is_some() {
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

        /*
        // 0. Track origin; this is gross and should be removed
        // TODO: Once this is a hashmap this grossness will go away
        let peer_ts_for_origin = message
            .core_msgs
            .iter()
            .find(|c| c.origin_hash == self.id.0)
            .map(|c| c.timestamp.clone());

        // 1. Sync state
        let mut responses = vec![];
        let mut transpositions = BTreeMap::new();
        let mut unknown_origins_to_peer: HashSet<OriginHash> = self.cores.keys().copied().collect();
        for core_msg in message.core_msgs.drain(..) {
            let origin_hash = core_msg.origin_hash;
            if let Some(val) = self.transpositions.get(&origin_hash) {
                transpositions.insert(origin_hash, val.clone());
                info!("Skipping handling of core_msg due to dead_origin");
                continue;
            }

            if let Some(core) = self.cores.get_mut(&origin_hash) {
                info!("Updating core {origin_hash:?}");
                unknown_origins_to_peer.remove(&core.origin_hash());
                let res = core.handle_message(core_msg);
                if let Some(res) = res {
                    responses.push(res);
                }
            } else {
                info!("New core {origin_hash:?}");
                if let Some(core) = PollinationCore::from_msg(core_msg) {
                    self.cores.insert(origin_hash, core);
                } else {
                    let peer_core = PollinationCore::empty(origin_hash);

                    responses.push(peer_core.heartbeat_message());
                    self.cores.insert(origin_hash, peer_core);
                }
            }
        }

        // 1b. Sync transpositions
        self.sync_transpositions(&message.transpositions);
        let unknown_origins_to_peer: HashSet<_> = unknown_origins_to_peer
            .drain()
            .filter(|origin| self.transpositions.contains_key(&origin))
            .collect();

        // 1bb. Determine if any additional updates are needed
        info!("Core Origins: {:?}", &self.cores);
        info!("Unknown Origins: {unknown_origins_to_peer:?}");
        info!("Transpositions: {:?}", self.transpositions);
        for origin in unknown_origins_to_peer {
            info!("Getting full update from {origin:?}");
            let Some(core) = self.cores.get(&origin) else {continue};
            let msg = core.full_update_message();
            responses.push(msg);
        }

        // 1c. Find better origin
        self.use_best_origin();

        // TODO: We do this twice, wth
        self.sync_transpositions(&message.transpositions);

        // 1d. Deal with death
        if self.transpositions.contains_key(&self.id.0) {
            warn!("Reincarnating");
            self.reincarnate();
        }

        self.recycle();

        // 2. Check if is there is a better origin if this is our own origin
        let better_origin = if self.is_own_origin() {
            self.find_better_origin()
        } else {
            None
        };

        info!("Better origin? {better_origin:?}");

        // 3. Add peer if they've requested
        if let Some(origin) = message.req_join
            && origin == self.id.0
        {
            self.split_id_for_peer(message.uuid, message.addr);
            /*
            if let Some(msg) = self.merge_origin_into_self(
                message.uuid,
                &peer_ts_for_origin.unwrap_or_else(|| EventTree::new()),
            ) {
                info!("added peer, hopefully");
                // TODO: Dedupe messages
                responses.push(msg);
            }
            */
        }

        // 4. Last-minute fix in case we lost our origin
        if self.transpositions.contains_key(&self.origin_hash()) {
            warn!("Origin hash in dead_origins unexpectedly");
            self.reincarnate();
        }

        // 5. Send if we have any update
        if !transpositions.is_empty() || better_origin.is_some() || !responses.is_empty() {
            info!("Sending response");
            Some(NodeMessage {
                uuid: self.uuid(),
                addr: self.addr().clone(),
                core_msgs: responses,
                req_join: better_origin,
                transpositions,
            })
        } else {
            info!("No response");
            None
        }
        */
    }

    fn merge_patches(&mut self, patches: &mut [CoreMessage<A>]) {
        for patch in patches.iter() {
            let patched_core = self.get_or_default_core_mut(patch.origin_hash);
            if let Some(patch) = &patch.patch {
                let (added, removed) = patched_core.core_map_mut().apply(patch.clone());
                debug!("added={added:?} removed={removed:?}");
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

        /*
        info!("Checking if should switch create transposition");
        let (new_origin, new_core) = self
            .cores
            .iter()
            .filter(|(_, c)| {
                c.get_peer(self.uuid()).is_some()
                    && c.unique_count() >= self.get_own_core().unique_count()
            })
            .max_by_key(|(_, c)| c.unique_count())?;
        */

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

    /*
    fn use_best_origin(&mut self) {
        info!(
            "Current (origin, id) {:?}, {} (with {} retries)",
            self.origin_hash(),
            self.id(),
            self.reincarnation_count
        );
        info!("Use best origin");

        if self.get_own_core_safe().is_none() {
            warn!("Bad origin; reincarnating");
            self.reincarnate();
        }

        let new_core = self
            .cores
            .iter()
            .filter(|(_, c)| {
                c.get_peer(self.uuid()).is_some()
                    && c.unique_count() > self.get_own_core().unique_count()
            })
            .max_by_key(|(_, c)| c.unique_count());

        if let Some((new_origin, new_core)) = new_core {
            info!("Using better origin! {new_origin:?}");
            assert!(*new_origin != self.origin_hash());
            let (new_id, _) = new_core.get_peer(self.uuid()).unwrap();

            if self.is_own_origin() {
                info!("Transposing self...");
                self.reincarnation_count += 1;

                let max_ts = new_core.timestamp().get_max(&new_id).unwrap();
                self.transpositions.insert(
                    self.origin_hash(),
                    (*new_origin, new_id.clone(), max_ts)
                );
            }

            // TODO: Ideally transfer all peers that aren't present

            self.id = (*new_origin, new_id);
            self.increment();
        }
    }
    */

    // TODO: Efficiency
    fn transpositions_sync(&mut self, transpositions: Option<&TranspositionMap>) {
        if let Some(transpositions) = transpositions {
            self.transpositions_merge(transpositions);
        }
        self.transpositions_flatten();
        self.transpositions_apply();
    }

    fn transpositions_merge(&mut self, transpositions: &TranspositionMap) {
        for (origin, val) in transpositions.iter() {
            if let Some(prev_val) = self.transpositions.insert(*origin, val.clone()) {
                // TODO: Because we flatten we can't assert its the same, but we can assert
                // that the end result is the same.
                //assert_eq!(prev_val, val.clone());
            }
        }
    }

    fn transpositions_flatten(&mut self) {
        let mut edits: Vec<(OriginHash, (OriginHash, IdTree, u64))> = vec![];
        for (&origin, (origin_to, id, lift)) in self.transpositions.iter() {
            let mut origin_to_new = origin_to;
            let mut id_new = id.clone();
            let mut lift_new = *lift;
            let mut changed = false;
            while let Some((origin_f, id_f, lift_f)) = self.transpositions.get(&origin_to_new) {
                changed = true;
                origin_to_new = origin_f;
                id_new = id_new.transpose(&id_f);
                lift_new += lift_f;
            }

            if changed {
                edits.push((origin, (*origin_to_new, id_new, lift_new)));
            }
        }

        for (origin, new_val) in edits.drain(..) {
            self.transpositions.insert(origin, new_val);
        }
    }

    fn transpositions_apply(&mut self) {
        let mut to_transpose: BTreeMap<_, _> = self
            .cores
            .iter()
            .filter_map(|(origin, _)| {
                if let Some(val) = self.transpositions.get(&origin) {
                    Some((*origin, val.clone()))
                } else {
                    None
                }
            })
            .collect();
        for (origin, (new_origin, offset, lift)) in mem::take(&mut to_transpose).iter() {
            debug!(
                "Transposing {origin:?} to  new_origin={new_origin:?} offset={offset} lift={lift}"
            );

            let own_origin = *origin == self.origin_hash();
            let own_uuid = self.uuid();

            let core = self.cores.remove(&origin).expect("Core to exist in map");
            let Some(mut patch) = core.full_patch() else {
                continue;
            };
            patch.transpose(offset, *lift);

            let core = self.get_or_default_core_mut(*new_origin);
            core.apply_patch(patch);

            if own_origin {
                if let Some((new_id, _)) = core.get_peer(own_uuid) {
                    self.id.1 = new_id;
                    self.id.0 = *new_origin;
                    self.increment();
                } else {
                    self.reincarnate();
                }
            }
        }
    }

    /*
    fn sync_transpositions(&mut self, transpositions: &BTreeMap<OriginHash, (OriginHash, IdTree, u64)>) {
        // TODO: Efficiency
        for (origin, val) in transpositions.iter() {
            if let Some(prev_val) = self.transpositions.insert(*origin, val.clone()) {
                assert_eq!(prev_val, val.clone());
            }
        }

        // Transpose known information
        let mut to_transpose: BTreeMap<_, _> = self
            .cores
            .iter()
            .filter_map(|(origin, _)| {
                if let Some(val) = self.transpositions.get(&origin) {
                    Some((*origin, val.clone()))
                } else {
                    None
                }
            })
            .collect();
        for (origin, (new_origin, offset, lift)) in mem::take(&mut to_transpose).iter() {
            info!("Transposing {origin:?} to  new_origin={new_origin:?} offset={offset} lift={lift}");

            let core = self.cores.remove(&origin).expect("Core to exist in map");
            let Some(mut patch) = core.full_patch() else {
                continue
            };
            patch.transpose(offset, *lift);

            let core = self.get_or_default_core_mut(*new_origin);
            core.apply_patch(patch);
        }
    }
    */

    fn add_peer_if_req(&mut self, message: &NodeMessage<A>) {
        let own_core = self.get_own_core();
        if own_core.get_peer(message.uuid).is_none() {
            self.split_id_for_peer(message.uuid, message.addr.clone());
        }
    }

    // TODO: Use membership_hash
    fn diff_patches(&self, message: &NodeMessage<A>) -> Vec<CoreMessage<A>> {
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
            let core = self.get_core(origin_hash).unwrap();
            let msg = core.heartbeat_message();
            res.push(msg);
        }

        res
    }

    fn diff_transpositions(&self, message: &NodeMessage<A>) -> TranspositionMap {
        message
            .core_msgs
            .iter()
            .filter_map(|p| {
                let val = self.transpositions.get(&p.origin_hash)?.clone();
                Some((p.origin_hash, val))
            })
            .collect()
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
        }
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
