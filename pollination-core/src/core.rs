use crate::{
    membership_hash::MembershipHash,
    message::CoreMessage,
    node_info::{NodeInfo, NodeStatus},
    origin_hash::OriginHash,
};
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, collections::HashSet, fmt::Debug};
use tracing::{debug, error, info, warn};
use treeclocks::{EventTree, IdTree, ItcMap, Patch};
use uuid::Uuid;

#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PollinationCore<A> {
    origin_hash: OriginHash,
    core_map: ItcMap<NodeInfo<A>>,
}

impl<A> PollinationCore<A> {
    pub fn membership_hash(&self) -> MembershipHash {
        // TODO: Efficiency
        MembershipHash::from_itc_map(&self.core_map)
    }

    pub fn origin_hash(&self) -> OriginHash {
        self.origin_hash
    }

    pub fn override_origin_hash(&mut self, origin_hash: OriginHash) {
        self.origin_hash = origin_hash;
    }
}

impl<A> PollinationCore<A>
where
    A: Clone + for<'a> Deserialize<'a> + Serialize + Debug + PartialEq,
{
    pub fn new(own_info: NodeInfo<A>) -> Self {
        let id = IdTree::One;
        let mut core_map = ItcMap::new();
        core_map.insert(id.clone(), own_info.clone());
        let origin_hash = OriginHash::from_uuid(own_info.uuid);
        Self {
            core_map,
            origin_hash,
        }
    }

    pub fn empty(origin: OriginHash) -> Self {
        Self {
            core_map: ItcMap::new(),
            origin_hash: origin,
        }
    }

    pub fn from_msg(message: CoreMessage<A>) -> Option<Self> {
        let core_map = ItcMap::from_patch(message.patch?);
        Some(Self {
            core_map,
            origin_hash: message.origin_hash,
        })
    }

    pub fn timestamp(&self) -> &EventTree {
        self.core_map.timestamp()
    }

    pub fn core_map(&self) -> &ItcMap<NodeInfo<A>> {
        &self.core_map
    }

    pub fn core_map_mut(&mut self) -> &mut ItcMap<NodeInfo<A>> {
        &mut self.core_map
    }

    pub fn get_peer(&self, uuid: Uuid) -> Option<(IdTree, &NodeInfo<A>)> {
        let id = find_first_valid_id(&self.core_map, uuid)?;
        let res = self.core_map.get(&id)?;
        Some((id, res))
    }

    pub fn unique_count(&self) -> usize {
        // TODO: Efficiency
        let unique_count = self
            .core_map
            .iter()
            .map(|(_, n)| n.uuid)
            .collect::<HashSet<_>>();
        unique_count.len()
    }

    // Insert value at IdTree location, returning removed IdTrees and their values.
    pub fn insert(&mut self, id: IdTree, value: NodeInfo<A>) -> Vec<(IdTree, NodeInfo<A>)> {
        let prev_ts = self.timestamp().clone();
        let removals = self.core_map.insert(id, value);
        assert_ne!(&prev_ts, self.timestamp());
        removals
    }

    /** Messages **/

    // TODO: Better name
    // TODO: Include membership_hash check
    pub fn find_response_msg(&self, timestamp: &EventTree) -> Option<CoreMessage<A>> {
        let patch = self.core_map.diff(timestamp)?;
        let mut msg = self.heartbeat_message();
        msg.patch = Some(patch);
        Some(msg)
    }

    #[tracing::instrument(skip_all, fields(origin=self.origin_hash().u64()))]
    pub fn heartbeat_message(&self) -> CoreMessage<A> {
        debug!("Heartbeat message");
        CoreMessage {
            timestamp: self.core_map.timestamp().clone(),
            origin_hash: self.origin_hash(),
            membership_hash: self.membership_hash(),
            unique_count: self.unique_count(),
            patch: None,
        }
    }

    // NOTE: Degrades to be heartbeat_message() if the timestamps are equal
    #[tracing::instrument(skip_all, fields(origin=self.origin_hash().u64(), timestamp))]
    pub fn update_message(&self, timestamp: &EventTree) -> CoreMessage<A> {
        debug!("Update message");
        let mut msg = self.heartbeat_message();
        msg.patch = self.core_map.diff(timestamp);
        msg
    }

    // NOTE: Degrades to be heartbeat_message() if the timestamps are equal
    #[tracing::instrument(skip_all, fields(origin=self.origin_hash().u64()))]
    pub fn full_update_message(&self) -> CoreMessage<A> {
        info!("Full update message");
        let mut msg = self.heartbeat_message();
        msg.patch = self.core_map.diff(&EventTree::new());
        msg
    }

    pub fn full_patch(&self) -> Option<Patch<NodeInfo<A>>> {
        self.core_map.diff(&EventTree::new())
    }

    /** Message Handling **/

    #[tracing::instrument(skip_all, fields(origin=self.origin_hash().u64()))]
    pub fn handle_message(&mut self, message: CoreMessage<A>) -> Option<CoreMessage<A>> {
        // TODO: core_map can be incomplete; definitely need a cache system or something
        //assert!(self.core_map.is_complete());

        let Some(patch) = message.patch else {
            return self.handle_no_patch_message(message);
        };

        self.apply_patch(patch);

        match self.timestamp().partial_cmp(&message.timestamp) {
            Some(Ordering::Greater) | None => Some(self.update_message(&message.timestamp)),
            Some(Ordering::Equal) => {
                if self.membership_hash() != message.membership_hash {
                    Some(self.full_update_message())
                } else {
                    None
                }
            }
            Some(Ordering::Less) => {
                error!(
                    "Incomplete update. {} != {}",
                    self.timestamp(),
                    message.timestamp
                );
                panic!("Timestamp is less than message timestamp; patch was incomplete");
            }
        }
    }

    #[tracing::instrument(skip_all)]
    fn handle_no_patch_message(&self, message: CoreMessage<A>) -> Option<CoreMessage<A>> {
        match self.timestamp().partial_cmp(&message.timestamp) {
            Some(Ordering::Greater) | None => {
                // We have some information peer doesn't have; sync before doing anything
                Some(self.update_message(&message.timestamp))
            }
            Some(Ordering::Less) => {
                // We need information
                Some(self.heartbeat_message())
            }
            Some(Ordering::Equal) => {
                if self.membership_hash() != message.membership_hash {
                    // We know there is a skew; send all the information we know.
                    Some(self.full_update_message())
                } else {
                    // We're all synced up; nothing to do
                    None
                }
            }
        }
    }

    /** Misc. Helper methods **/

    #[tracing::instrument(skip_all)]
    #[deprecated]
    pub fn apply_patch(&mut self, patch: Patch<NodeInfo<A>>) {
        // TODO: Do something with the return here?
        self.core_map.apply(patch);
        /*
        let own_map_tree = self.core_map.to_itc_map_tree();
        let peer_map = ItcMap::from_patch(patch);
        let peer_map_tree = peer_map.to_itc_map_tree();
        let mut outcome = crate::apply_patch::apply_patch(&own_map_tree, &peer_map_tree);

        let mut all_ids = IdTree::zero();
        let mut inserts = outcome
            .insert
            .drain(..)
            .map(|(id, val)| (id, val.clone()))
            .collect::<Vec<_>>();

        for (id, val) in inserts.drain(..) {
            debug!("Insert id={id} value={val}");
            all_ids = all_ids.join(id.clone());
            self.core_map.insert_without_event(id, val.clone());
        }

        let new_timestamp = self.timestamp().clone().join(peer_map.timestamp().clone());
        let new_ts_diff = new_timestamp.clone().diff(self.timestamp());
        if all_ids != IdTree::zero() && !new_ts_diff.contains(&all_ids) {
            // TODO: This maybe should be a panic?
            // XXX: I feel like this should panic
            error!(
                "New TS doesn't contain all updates: new_ts_diff={new_ts_diff}, all_ids={all_ids}"
            );
        }
        self.core_map.set_timestamp(new_timestamp);
        info!("Clean timestamp update");
        if !self.core_map.is_complete() {
            error!("Core_map is incomplete after patch; will crash");
        }
        */
    }

    /// Returns whether or not peers were added
    pub fn add_peers_from_patch(
        &mut self,
        own_id: &IdTree,
        patch: Patch<NodeInfo<A>>,
    ) -> Option<IdTree> {
        // TODO: Efficiency
        let peer_map = ItcMap::from_patch(patch);

        let mut peers = vec![];
        for (_, node) in peer_map.iter() {
            // TODO: Horribly inefficient; does it matter?
            if find_first_valid_id(&self.core_map, node.uuid).is_some() {
                continue;
            }

            peers.push(node.clone());
        }

        if peers.is_empty() {
            info!("No peers to add");
            None
        } else {
            info!("Peers to add; sending provide member message");
            Some(self.add_peers(own_id, peers))
        }
    }

    // Evenly divide the Self address space and distribute to peers. Then, assign every nodes
    // information to the map.
    pub fn add_peers(&mut self, own_id: &IdTree, mut peers: Vec<NodeInfo<A>>) -> IdTree {
        // TODO: Efficiency
        let mut peers: Vec<_> = peers
            .drain(..)
            .filter(|p| find_first_valid_id(&self.core_map, p.uuid).is_none())
            .collect();

        let own_info = self
            .core_map
            .get(&own_id)
            .expect("ID not in the ItcMap; unable to fork it.")
            .clone();
        let mut new_ids = own_id.clone().fork_many(peers.len() + 1);
        let return_id = new_ids[0].clone();
        self.insert(return_id.clone(), own_info);

        assert_eq!(new_ids.len(), peers.len() + 1);

        for (new_id, info) in new_ids.drain(1..).zip(peers.drain(..)) {
            let removals = self.insert(new_id.clone(), info);
            // There should be no removals, as inserting our own info should have removed ourselves
            // already.
            assert!(removals.is_empty());
        }

        return_id
    }

    /* Recycling */

    pub fn recycle(&mut self, uuid: Uuid, own_id: &IdTree) -> Option<IdTree> {
        self.recycle_duplicate_self(uuid, own_id);
        self.recycle_dead_peers(own_id)
    }

    fn recycle_duplicate_self(&mut self, uuid: Uuid, own_id: &IdTree) {
        let mut to_remove = vec![];

        for (id, value) in self.core_map.iter() {
            if value.uuid == uuid && id != own_id && value.status != NodeStatus::Dead {
                to_remove.push((id.clone(), value.clone()));
            }
        }

        for (id, mut value) in to_remove.drain(..) {
            debug!("Marking duplicate as dead: id={id} value={value}");
            value.status = NodeStatus::Dead;
            self.insert(id, value);
        }
    }

    #[tracing::instrument(skip_all)]
    fn recycle_dead_peers(&mut self, own_id: &IdTree) -> Option<IdTree> {
        debug!("Recycling old IDs");
        let dead_peers: Option<IdTree> = self
            .core_map
            .iter()
            .filter_map(|(id, info)| {
                if info.status == NodeStatus::Dead {
                    Some(id.to_owned())
                } else {
                    None
                }
            })
            .reduce(|acc, id| acc.join(id));

        let Some(dead_peers) = dead_peers else {
            return None;
        };

        debug!("Dead peers, attempting to recycle");
        let new_id = crate::recycling::recycle_ids(own_id.clone(), dead_peers);
        if *own_id != new_id {
            info!("Old IDs recycled, new_id={new_id}");
            Some(new_id)
        } else {
            None
        }
    }
}

impl<A: std::fmt::Debug> std::fmt::Display for PollinationCore<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::result::Result<(), std::fmt::Error> {
        let map = self
            .core_map
            .iter()
            .map(|(id, info)| {
                /*
                format!(
                    "{} => {{ {:?}::{} timestamp={} status={:?} }}",
                    id, info.addr, info.uuid, info.timestamp, info.status
                )
                */
                format!("{id} => {info}")
            })
            .collect::<Vec<_>>();

        let map = map.join(", ");

        write!(
            f,
            "timestamp={}, membership_hash={:?}, map={}",
            self.core_map.timestamp(),
            self.membership_hash(),
            map,
        )
    }
}

// TODO: This could be expanded to "find_ids"; though probably a smarter ID selection & reorg is
// better long-term
// TODO: Realistically this makes sense as a secondary index, not like this...
fn find_first_valid_id<A>(map: &ItcMap<NodeInfo<A>>, uuid: Uuid) -> Option<IdTree> {
    map.iter()
        .find(|(_, info)| info.uuid == uuid && info.status == NodeStatus::Healthy)
        .map(|(id, _)| id)
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::uuid;

    #[test]
    fn test_basic_sync_0() {
        let mut pc0 = PollinationCore::new(uuid!("6008eb2a-7387-41d6-976d-6c66904d19c6"), 0);
        let mut pc1 = PollinationCore::new(uuid!("eb06c0df-c501-4800-852e-a9f619cd8163"), 1);

        let msg = pc0.heartbeat_message();
        println!("{msg}");
        let msg = pc1.handle_message(msg).expect("Message");
        println!("{msg}");
        let msg = pc0.handle_message(msg).expect("Message");
        println!("{msg}");
        let msg = pc1.handle_message(msg).expect("Message");
        println!("{msg}");
        let msg = pc0.handle_message(msg).expect("Message");
        println!("{msg}");
        let msg = pc1.handle_message(msg).expect("Message");
        println!("{msg}");
    }
}
