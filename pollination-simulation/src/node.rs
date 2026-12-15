pub use pollination::{treeclocks::EventTree, *};
use pollination_simulator::{Config, Delivery, NodeIndex, Simulee};
use rand::{
    distr::{Distribution, weighted::WeightedIndex},
    prelude::*,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct SimulatedPollinationNode {
    inner: PollinationNode<NodeIndex>,
    last_heartbeat_time: u64,
    last_join_req_time: u64,
}

impl SimulatedPollinationNode {
    pub fn membership_hash(&self) -> MembershipHash {
        self.inner.get_own_core().membership_hash()
    }

    pub fn origin_hash(&self) -> OriginHash {
        self.inner.origin_hash()
    }

    pub fn inner(&self) -> &PollinationNode<NodeIndex> {
        &self.inner
    }
}

impl Simulee for SimulatedPollinationNode {
    type Config = PollinationConfig;
    type Message = NodeMessage<NodeIndex>;
    type HistoricalEvent = PollinationEvent;

    fn new<R: Rng + ?Sized>(rng: &mut R, _config: &Config<Self::Config>, id: NodeIndex) -> Self {
        let inner = PollinationNode::new(Uuid::from_u128(rng.random()), id);
        Self {
            inner,
            last_heartbeat_time: rng.random_range(0..100),
            last_join_req_time: 0,
        }
    }

    #[allow(clippy::type_complexity)]
    fn step<R: Rng + ?Sized>(
        &mut self,
        rng: &mut R,
        config: &Config<Self::Config>,
        nodes: &[NodeIndex],
        wall_time: u64,
        delivery: &mut Option<Delivery<Self::Message>>,
    ) -> Option<(Self::HistoricalEvent, Vec<(NodeIndex, Self::Message)>)> {
        let mut events = vec![];
        let mut weights = vec![];

        if delivery.is_some() {
            events.push(StepOptions::HandleMessage);
            weights.push(1000);
        }

        // TODO: Make this number configurable
        if wall_time - self.last_heartbeat_time > 50 {
            events.push(StepOptions::Heartbeat);
            weights.push(100);
            self.last_heartbeat_time = wall_time;
        }

        if self.inner.sent_join_req {
            if wall_time - self.last_join_req_time > 100 {
                self.last_join_req_time = wall_time;
                self.inner.sent_join_req = false;
            }
        }

        events.push(StepOptions::Skip);
        weights.push(1);

        let dist = WeightedIndex::new(&weights).expect("Invalid random weights");
        let event = events[dist.sample(rng)];

        match event {
            StepOptions::Skip => None,
            StepOptions::Heartbeat => {
                self.inner.increment();
                let msg = self.inner.heartbeat_message();

                let msgs = nodes
                    .iter()
                    .sample(rng, config.custom.rand_robin_count)
                    .into_iter()
                    .map(|id| (*id, msg.clone()))
                    .collect();

                Some((PollinationEvent::Heartbeat, msgs))
            }
            StepOptions::HandleMessage => {
                let mail = delivery.as_mut()?.take();
                let from = mail.from;
                let msg = mail.msg;

                let res = self.inner.handle_message(msg);
                match res {
                    Some(msg) => Some((PollinationEvent::HandleMessage, vec![(from, msg)])),
                    None => Some((PollinationEvent::HandleMessage, vec![])),
                }
            }
        }
    }
}

#[derive(Debug, Copy, Clone)]
enum StepOptions {
    Heartbeat,
    HandleMessage,
    Skip,
}

#[derive(Debug)]
pub enum PollinationEvent {
    Heartbeat,
    HandleMessage,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PollinationConfig {
    pub rand_robin_count: usize,
}
