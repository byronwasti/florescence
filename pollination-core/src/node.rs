use crate::{
    message::CoreMessage,
    membership_hash::MembershipHash,
    origin_hash::OriginHash,
    core::PollinationCore,
    node_info::{NodeInfo, NodeStatus},
};
use treeclocks::IdTree;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use std::{
    fmt::Debug,
    collections::HashMap,
};

pub struct PollinationNode<A> {
    own_info: NodeInfo<A>,
    id: (OriginHash, IdTree),
    cores: HashMap<OriginHash, PollinationCore<A>>,
    dead_origins: Vec<OriginHash>,
}

impl<A> PollinationNode<A>
where
    A: Clone + for<'a> Deserialize<'a> + Serialize + Debug + PartialEq, 
{
    pub fn new(uuid: Uuid, addr: A) -> Self {
        let own_info = NodeInfo::new(uuid, addr);
        let core = PollinationCore::new(own_info.clone());
        let origin = core.origin_hash();
        let mut cores = HashMap::new();
        cores.insert(origin, core);
        Self {
            own_info,
            id: (origin, IdTree::One),
            cores,
            dead_origins: vec![],
        }
    }

    pub fn handle_message(&mut self, message: NodeMessage<A>) -> Option<NodeMessage<A>> {
        for core_msg in message.core_msgs {
        }
        todo!()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct NodeMessage<A> {
    pub uuid: Uuid,
    core_msgs: Vec<CoreMessage<A>>,
    req_join: Option<OriginHash>,
    dead_origin: Vec<OriginHash>,
}
