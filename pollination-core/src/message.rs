use crate::{membership_hash::MembershipHash, node_info::NodeInfo, origin_hash::OriginHash};
use serde::{Deserialize, Serialize};
use treeclocks::{EventTree, IdTree, Patch};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreMessage<A> {
    pub origin_hash: OriginHash,
    pub membership_hash: MembershipHash,
    pub unique_count: usize,

    // TODO: These two should be | 
    pub timestamp: EventTree,
    pub patch: Option<Patch<NodeInfo<A>>>,
}

impl<A: std::fmt::Debug> std::fmt::Display for CoreMessage<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::result::Result<(), std::fmt::Error> {
        write!(
            f,
            "PollinationMessage {{timestamp={} origin_hash={} membership_hash={} unique_count={} patch={} }}",
            self.timestamp,
            self.origin_hash.u64(),
            self.membership_hash.u64(),
            self.unique_count,
            if let Some(patch) = &self.patch {
                format!("{patch}")
            } else {
                "None".to_string()
            },
        )
    }
}
