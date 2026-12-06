use crate::{
    message::CoreMessage,
    membership_hash::MembershipHash,
    origin_hash::OriginHash,
    core::PollinationCore,
    node_info::{NodeInfo, NodeStatus},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use std::{
    fmt::Debug,
    collections::HashMap,
};

pub struct PollinationNode<A> {
    own_info: NodeInfo<A>,
    origin: OriginHash,
    cores: HashMap<OriginHash, PollinationCore<A>>,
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
            origin,
            cores,
        }
    }

    pub fn handle_message(&mut self, message: NodeMessage<A>) -> Option<NodeMessage<A>> {
        todo!()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct NodeMessage<A> {
    pub uuid: Uuid,
    cores: Vec<CoreMessage<A>>,
}
