use petgraph::{graph::NodeIndex, stable_graph::StableGraph};
use rand::{Rng, RngExt, SeedableRng, seq::SliceRandom};
use rand_chacha::ChaCha12Rng;
use rand_distr::{Distribution, Poisson};
use thiserror::Error;

use crate::{config::*, history::*, sim_node::*, traits::*};

pub struct Sim<S: Simulee> {
    pub history: History<S>,
    // TODO: The usage of PetGraph for this is entirely unnecessary
    nodes: StableGraph<SimNode<S>, ()>,
    rng: ChaCha12Rng,
    panic_msg: Option<String>,
    config: Config<S::Config>,
}

impl<S: Simulee> Sim<S> {
    pub fn new(config: Config<S::Config>) -> Self {
        let history = History::default();
        let mut rng = ChaCha12Rng::seed_from_u64(config.seed);
        let nodes = new_graph(&mut rng, &config);

        Self {
            history,
            rng,
            nodes,
            panic_msg: None,
            config,
        }
    }

    pub fn set_config(&mut self, config: Config<S::Config>) {
        self.config = config;
        // TODO: Reset the attributes that need resetting
        todo!();
    }

    pub fn step(&mut self) -> Result<(), SimError> {
        if let Some(panic_msg) = &self.panic_msg {
            return Err(SimError::Panic(panic_msg.clone()));
        }
        let record = self.step_inner();
        self.propagate_events(&record);
        self.history.record(record);

        Ok(())
    }

    pub fn dangerous_get_rng(&mut self) -> &mut ChaCha12Rng {
        &mut self.rng
    }

    fn step_inner(&mut self) -> HistoricalRecord<S> {
        let nodes = self.random_ordering();
        for node in nodes.iter() {
            let node = self.nodes.node_weight_mut(*node).expect("Node to exist");
            match node.step(
                &mut self.rng,
                self.history.wall_time(),
                &self.config,
                &nodes,
            ) {
                Ok(record) => {
                    return HistoricalRecord::NodeEvent(record);
                }
                Err(SimNodeError::NoAction) => continue,
                Err(err) => {
                    let err_msg = err.to_string();
                    self.panic_msg = Some(err_msg.clone());
                    return HistoricalRecord::Error(node.id, err_msg);
                }
            }
        }

        HistoricalRecord::NoEvent
    }

    fn propagate_events(&mut self, record: &HistoricalRecord<S>) {
        let HistoricalRecord::NodeEvent(record) = record else {
            return;
        };
        let wall_time = self.history().wall_time();

        for (id, msg) in record.msgs_out.iter() {
            let delivery_time = self.random_delivery_time();
            let tie_break = self.rng.random();
            let node = self.nodes.node_weight_mut(*id).expect("Node to exist");
            node.push_mailbox(record.id, msg.clone(), delivery_time, tie_break);
        }
    }

    fn random_delivery_time(&mut self) -> u64 {
        let poi = Poisson::new(self.config.message_jitter as f64).unwrap();
        self.config.message_latency + poi.sample(&mut self.rng) as u64
    }

    fn random_ordering(&mut self) -> Vec<NodeIndex> {
        let mut node_ids: Vec<_> = (0..self.nodes.node_count()).map(NodeIndex::new).collect();
        // XXX: Ideally we go through a random order of the nodes each time, but for some
        // reason this introduces non-determinism and I haven't been able to root-cause why.
        node_ids.shuffle(&mut self.rng);
        node_ids
    }

    pub fn history(&self) -> &History<S> {
        &self.history
    }

    pub fn history_mut(&mut self) -> &mut History<S> {
        &mut self.history
    }

    pub fn panic_msg(&self) -> Option<&str> {
        self.panic_msg.as_deref()
    }

    pub fn get_node(&self, idx: NodeIndex) -> Option<&SimNode<S>> {
        self.nodes.node_weight(idx)
    }

    pub fn graph(&self) -> &StableGraph<SimNode<S>, ()> {
        &self.nodes
    }

    pub fn nodes(&self) -> impl Iterator<Item = &SimNode<S>> {
        self.nodes.node_weights()
    }

    pub fn node_ids(&self) -> Vec<NodeIndex> {
        self.nodes.node_weights().map(|x| x.id).collect()
    }

    pub fn has_converged<F, U>(&self, compare_key_fn: F) -> bool
    where
        F: Fn(&S) -> U,
        U: PartialEq,
    {
        self.has_converged_inner(compare_key_fn).unwrap_or(false)
    }

    fn has_converged_inner<F, U>(&self, compare_key_fn: F) -> Option<bool>
    where
        F: Fn(&S) -> U,
        U: PartialEq,
    {
        let mut nodes = self.nodes();
        let Some(first) = nodes.next() else {
            return Some(true);
        };

        let first = compare_key_fn(first.inner()?);
        for n in nodes {
            if compare_key_fn(n.inner()?) != first {
                return Some(false);
            }
        }

        Some(true)
    }
}

fn new_graph<R: Rng + ?Sized, S: Simulee>(
    rng: &mut R,
    config: &Config<S::Config>,
) -> StableGraph<SimNode<S>, ()> {
    let mut nodes = StableGraph::new();

    for index in 0..config.node_count {
        let id = NodeIndex::new(index);
        nodes.add_node(SimNode::new(rng, config, id));
    }

    nodes
}

#[derive(Debug, Error)]
pub enum SimError {
    #[error("Panic occurred: {0}")]
    Panic(String),
}
