#![allow(unused)]
use crate::sub_app::SubApp;
use crate::widgets::{ForceGraphSettingsWidget, ForceGraphState, ForceGraphWidget};
use egui::{
    CollapsingHeader, Color32, Frame, Painter, Pos2, Rect, RichText, Scene, ScrollArea, Sense,
    Shape, Stroke, Ui, Vec2, emath, pos2, vec2,
};
use egui_plot::{HoverPosition, Legend, Line, Plot, PlotPoints};
use pollination_simulation::{
    node::{
        CoreMessage, NodeInfo, NodeMessage, PollinationConfig, PollinationCore, PollinationEvent,
        PollinationNode, SimulatedPollinationNode, TranspositionMap,
    },
    treeclocks::ItcMap,
};
use pollination_simulator::{
    Config, Mail, NodeIndex, Sim, SimNode, Simulee, history::HistoricalRecord,
};
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher as _},
};

const STORAGE_KEY: &str = "tab.simulator";

pub struct SimulatorApp {
    d: DurableState,
    e: EphemeralState,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct DurableState {
    sim_config: Config<PollinationConfig>,
    step_count: usize,
    convergence_step_count: usize,
    jump_to: usize,
    show_history: bool,
    truncate_history: bool,
    truncate_to: usize,
    filter_to_node: bool,
    filter_to_node_val: usize,
}

impl Default for DurableState {
    fn default() -> Self {
        Self {
            step_count: 1,
            convergence_step_count: 100,
            jump_to: 0,
            sim_config: Config {
                node_count: 3,
                seed: 1234,
                message_queue_size: 5,
                message_latency: 15,
                message_jitter: 1,
                custom: PollinationConfig {
                    rand_robin_count: 2,
                },
            },
            show_history: true,
            truncate_history: true,
            truncate_to: 1000,
            filter_to_node: false,
            filter_to_node_val: 0,
        }
    }
}

struct EphemeralState {
    sim: Sim<SimulatedPollinationNode>,
    step: bool,
    scene: Rect,
    force_graph_state: ForceGraphState,
    run_to_convergence: bool,
    plot_cache_membership: Cached<MembershipPlotSeries>,
    plot_cache_origin: Cached<OriginPlotSeries>,
}

impl EphemeralState {
    fn new(saved: &DurableState) -> Self {
        let sim = Sim::new(saved.sim_config.clone());
        let mut force_graph_state = ForceGraphState::new(sim.graph());
        force_graph_state.run_force_simulation();
        Self {
            sim,
            step: false,
            scene: Rect::from_two_pos(Pos2::new(-500.0, -300.0), Pos2::new(500.0, 300.0)),
            force_graph_state,
            run_to_convergence: false,
            plot_cache_membership: Cached::new(),
            plot_cache_origin: Cached::new(),
        }
    }
}

impl SubApp for SimulatorApp {
    fn name(&self) -> &'static str {
        "Simulator"
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, STORAGE_KEY, &self.d);
    }

    fn logic(&mut self, ctx: &egui::Context) {
        if self.e.step {
            println!("Simulation Step ({}x)", self.d.step_count);
            self.run_steps_by_count();
        }

        if self.d.truncate_history {
            self.e.sim.history_mut().truncate(self.d.truncate_to);
        }

        if self.e.run_to_convergence && !has_converged(&self.e.sim) {
            self.run_until_convergence();
            ctx.request_repaint();
        } else {
            self.e.run_to_convergence = false;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        self.draw_history(ui);
        self.draw_membership_hash_distribution(ui);
        self.draw_controls(ui);
        self.draw_scene(ui);
    }
}

impl SimulatorApp {
    pub fn new(storage: Option<&dyn eframe::Storage>) -> Self {
        let saved = storage
            .and_then(|storage| eframe::get_value(storage, STORAGE_KEY))
            .unwrap_or_default();

        Self {
            e: EphemeralState::new(&saved),
            d: saved,
        }
    }

    fn reset(&mut self) {
        let scene = self.e.scene;
        self.e = EphemeralState::new(&self.d);
        self.e.force_graph_state.run_force_simulation();
        for _ in 0..self.d.jump_to + 1 {
            self.e.sim.step();
        }
        self.invalidate_caches();
        self.e.scene = scene;
    }

    fn invalidate_caches(&mut self) {
        self.e.plot_cache_membership.invalidate();
        self.e.plot_cache_origin.invalidate();
        //self.e.force_graph_state.run_force_simulation();
    }

    fn run_steps_by_count(&mut self) {
        for _ in 0..self.d.step_count {
            self.e.sim.step();
        }
        self.invalidate_caches();
    }

    fn run_until_convergence(&mut self) {
        for _ in 0..self.d.convergence_step_count {
            self.e.sim.step();

            if has_converged(&self.e.sim) {
                break;
            }
        }
        self.invalidate_caches();
    }

    fn draw_history(&mut self, ui: &mut egui::Ui) {
        egui::Panel::right("History")
            .drag_to_open(true)
            .show_collapsible(ui, &mut self.d.show_history, |ui| {
                ui.checkbox(&mut self.d.truncate_history, "Truncate history");
                if self.d.truncate_history {
                    ui.add(
                        egui::Slider::new(&mut self.d.truncate_to, 1..=10000).text("Truncate to"),
                    );
                }

                ui.checkbox(&mut self.d.filter_to_node, "Filter to Node");
                ui.add(
                    egui::Slider::new(
                        &mut self.d.filter_to_node_val,
                        0..=self.d.sim_config.node_count,
                    )
                    .text("Node Id"),
                );

                let history = self.e.sim.history();
                ui.label(format!("Event time {}", history.time()));
                ui.label(format!("Wall time {}", history.wall_time()));

                ui.separator();

                ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        for (offset, record) in
                            history.records_iter().enumerate().filter(|(_, rec)| {
                                if self.d.filter_to_node
                                    && let Some(id) = rec.node_id()
                                {
                                    // TODO: Safer convert
                                    id == NodeIndex::from(self.d.filter_to_node_val as u32)
                                } else {
                                    true
                                }
                            })
                        {
                            match record {
                                HistoricalRecord::NodeEvent(record) => {
                                    let from_node = if matches!(
                                        record.event,
                                        PollinationEvent::HandleMessage
                                    ) {
                                        let msg = record.msg_in.as_ref().expect("Some message");
                                        format!("from={:?}", msg.from)
                                    } else {
                                        String::new()
                                    };

                                    // TODO: Move this into the historical record, this is a silly thing
                                    // to do
                                    let event_time =
                                        history.time() - history.len() as u64 + offset as u64;
                                    ui.collapsing(
                                        format!(
                                            "{event_time} NodeId={:?} event={:?} {} ({:?})",
                                            record.id,
                                            record.event,
                                            from_node,
                                            record.snapshot.origin_hash()
                                        ),
                                        |ui| {
                                            ui.collapsing("Pre Node State", |ui| {
                                                draw_node_info(ui, record.snapshot.inner());
                                            });
                                            ui.collapsing("Msg In", |ui| {
                                                draw_mail(ui, record.msg_in.as_ref(), offset);
                                            });
                                            ui.collapsing("Msgs Out", |ui| {
                                                // TODO: Figure out how to get these to work
                                                /*
                                                for (idx, (node_idx, msg)) in
                                                    record.msgs_out.iter().enumerate()
                                                {
                                                    ui.label(format!("For {node_idx:?}"));
                                                    draw_msg(ui, msg, idx + 100000);
                                                }
                                                */
                                            });
                                        },
                                    );
                                }
                                HistoricalRecord::NoEvent => {
                                    ui.label("No event took place.");
                                }
                                HistoricalRecord::Error(node_id, error) => {
                                    ui.label(format!("{node_id:?} had an error {error}"));
                                }
                            }
                        }
                    });
            });
    }

    fn draw_controls(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("Sim Controls").show(ui, |ui| {
            ScrollArea::vertical().auto_shrink(true).show(ui, |ui| {
                self.draw_scene_stats(ui);

                ui.horizontal(|ui| {
                    ui.label("Seed");
                    ui.add(egui::DragValue::new(&mut self.d.sim_config.seed).speed(1));
                });
                ui.add(
                    egui::Slider::new(&mut self.d.sim_config.node_count, 0..=1000)
                        .text("Node count"),
                );
                ui.add(
                    egui::Slider::new(&mut self.d.sim_config.message_queue_size, 0..=100)
                        .text("Message queue size"),
                );
                ui.add(
                    egui::Slider::new(&mut self.d.jump_to, 0..=100000)
                        .logarithmic(true)
                        .clamping(egui::SliderClamping::Never)
                        .text("Jump To"),
                );

                if ui.button("Reset").clicked() {
                    self.reset();
                }

                ui.separator();

                ui.add(
                    egui::Slider::new(&mut self.d.step_count, 1..=1000)
                        .logarithmic(true)
                        .clamping(egui::SliderClamping::Never)
                        .text("Step Count"),
                );
                self.e.step = ui.button("Step").clicked();
                if let Some(panic) = self.e.sim.panic_msg() {
                    ui.label(format!("PANIC {panic}"));
                }

                ui.add(
                    egui::Slider::new(&mut self.d.convergence_step_count, 1..=1000)
                        .logarithmic(true)
                        .clamping(egui::SliderClamping::Never)
                        .text("Convergence Step Count"),
                );
                ui.toggle_value(&mut self.e.run_to_convergence, "Run to convergence");
                if self.e.run_to_convergence {
                    ui.spinner();
                }
            })
        });
    }

    fn draw_membership_hash_distribution(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("Membership Hash Distribution")
            .min_size(30.0)
            .resizable(true)
            .show(ui, |ui| {
                ui.columns_const(|[left, right]| {
                    draw_membership_hash_distribution_plot(
                        left,
                        &mut self.e.plot_cache_membership,
                        &self.e.sim,
                    );
                    draw_origin_hash_distribution_plot(
                        right,
                        &mut self.e.plot_cache_origin,
                        &self.e.sim,
                    );
                });
                /*
                ui.horizontal(|ui| {
                    draw_membership_hash_distribution_plot(ui, &mut self.e.plot_cache_membership, &self.e.sim);
                    ui.separator();
                    draw_origin_hash_distribution_plot(ui, &mut self.e.plot_cache_origin, &self.e.sim);
                });
                */
            });
    }

    fn draw_scene(&mut self, ui: &mut egui::Ui) {
        let frame = egui::containers::Frame::central_panel(ui.style());

        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            let mut rect = self.e.scene;
            Scene::new()
                .max_inner_size([350.0, 1000.0])
                .zoom_range(0.1..=10.0)
                .show(ui, &mut rect, |ui| {
                    ui.add(
                        ForceGraphWidget::new(&mut self.e.force_graph_state)
                            .with_node_color_provider(&|id: u32| {
                                let node = self.e.sim.get_node(id.into()).expect("node");
                                let (membership_hash, origin_hash) =
                                    if let Some(inner) = node.inner() {
                                        (inner.membership_hash(), inner.origin_hash())
                                    } else {
                                        return (Color32::RED, Color32::RED);
                                    };
                                (
                                    hashable_to_color(origin_hash),
                                    hashable_to_color(membership_hash),
                                )
                            })
                            .with_node_info_provider(&|ui, id| {
                                let Some(node) = self.e.sim.get_node(id) else {
                                    return;
                                };
                                draw_sim_node_info(ui, node);
                            }),
                    )
                });
            self.e.scene = rect;
        });
    }

    fn draw_scene_stats(&self, ui: &mut Ui) {
        Frame::group(ui.style()).show(ui, |ui| {
            ui.label(format!("Seconds since start: {:.3}s", ui.input(|i| i.time)));
            ui.label(format!("Rect: {:#?}", self.e.scene));
            ui.label(format!("Event Time: {:#?}", self.e.sim.history.time()));
            ui.label(format!("Wall Time: {:#?}", self.e.sim.history.wall_time()));
            ui.shrink_width_to_current();
        });
    }
}

fn hashable_to_color<T: Hash>(hashable: T) -> Color32 {
    let mut hasher = DefaultHasher::new();
    hashable.hash(&mut hasher);
    let hash = hasher.finish();
    let red = hash as u8;
    let green = (hash >> 8) as u8;
    let blue = (hash >> 16) as u8;
    Color32::from_rgb(red, green, blue)
}

fn has_converged(sim: &Sim<SimulatedPollinationNode>) -> bool {
    sim.has_converged(|s: &SimulatedPollinationNode| (s.membership_hash(), s.origin_hash()))
}

struct Cached<U> {
    inner: Option<U>,
}

impl<U> Cached<U> {
    pub fn new() -> Self {
        Self { inner: None }
    }

    pub fn store(&mut self, inner: U) {
        self.inner = Some(inner);
    }

    pub fn invalidate(&mut self) {
        self.inner = None;
    }

    pub fn get<F>(&mut self, getter: F) -> &U
    where
        F: FnOnce() -> U,
    {
        if self.inner.is_none() {
            self.inner = Some(getter());
        }

        self.inner.as_ref().expect("cached value doesn't exist")
    }
}

/* Pseudo Components */

fn draw_sim_node_info(ui: &mut Ui, node: &SimNode<SimulatedPollinationNode>) {
    egui::ScrollArea::vertical()
        .auto_shrink(true)
        .show(ui, |ui| {
            ui.label(format!("Node Index: {}", node.id.index()));

            {
                let Some(node) = node.inner() else { return };
                let node = node.inner();

                let json = serde_json::to_string(&node).unwrap();
                if ui.button("Copy node json to Clipboard").clicked() {
                    ui.copy_text(json);
                }

                draw_node_info(ui, node);
            }

            ui.collapsing("Mailbox", |ui| {
                for (idx, mail) in node.mailbox.iter().enumerate() {
                    ui.collapsing(format!("Mail {idx}"), |ui| draw_mail(ui, Some(mail), idx));
                    //ui.label(format!("{} -> {:?}", mail.from.index(), mail.msg));
                }
            });
        });
}

fn draw_node_info(ui: &mut Ui, node: &PollinationNode<NodeIndex>) {
    ui.label(format!("UUID: {}", node.uuid()));
    ui.label(format!("Addr: {:?}", node.addr()));
    ui.label(format!("is_own_origin: {}", node.is_own_origin()));
    ui.label(format!("own_info: {:?}", node.own_info()));
    ui.label(format!(
        "origin: {:?} id: {}",
        node.origin_hash(),
        node.id()
    ));
    draw_transpositions(ui, node.transpositions());
    for (origin, core) in node.cores() {
        ui.collapsing(format!("Origin {origin:?}"), |ui| {
            draw_core_info(ui, core);
        });
    }
}

fn draw_core_info(ui: &mut Ui, core: &PollinationCore<NodeIndex>) {
    ui.label(format!("Origin Hash: {:?}", core.origin_hash()));
    ui.label(format!("Membership Hash: {:?}", core.membership_hash()));
    ui.label(format!("Timestamp: {}", core.timestamp()));
    draw_node_mapping(ui, core.core_map());
    let json = serde_json::to_string(core).expect("Unable to serialize core");
    ui.collapsing("json", |ui| {
        ui.label(json.clone());
    });
    if ui.button("Copy core json to Clipboard").clicked() {
        ui.copy_text(json);
    }
}

fn draw_node_mapping(ui: &mut Ui, core_map: &ItcMap<NodeInfo<NodeIndex>>) {
    ui.collapsing(format!("Map ({})", core_map.len()), |ui| {
        for (id, d) in core_map.iter() {
            ui.label(format!("{id} -> {d:?}"));
        }
    });
    let json = serde_json::to_string(&core_map).expect("Unable to serialize mapping");
    if ui.button("Copy core_map json to Clipboard").clicked() {
        ui.copy_text(json);
    };
}

fn draw_mail(ui: &mut egui::Ui, msg: Option<&Mail<NodeMessage<NodeIndex>>>, idx: usize) {
    let Some(msg) = msg else {
        ui.label("None");
        return;
    };

    ui.label(format!("From: {:?}", msg.from));
    ui.label(format!("Delivery: {}", msg.delivery_time));
    draw_msg(ui, &msg.msg, idx);

    ui.collapsing("struct", |ui| {
        ui.label(format!("{:?} => {:?}", msg.from, msg.msg));
    });
}

fn draw_msg(ui: &mut egui::Ui, msg: &NodeMessage<NodeIndex>, idx: usize) {
    ui.label(format!("Uuid: {}", msg.uuid));
    ui.label(format!("Addr: {:?}", msg.addr));
    ui.label(format!("Origin: {:?}", msg.origin_hash));
    ui.push_id(idx, |ui| {
        draw_transpositions(ui, &msg.transpositions);
    });
    for core_msg in msg.core_msgs.iter() {
        ui.collapsing(format!("Origin {:?}", core_msg.origin_hash), |ui| {
            draw_core_msg(ui, core_msg);
        });
    }

    if ui.button("Copy msg json to Clipboard").clicked() {
        ui.copy_text(serde_json::to_string(&msg).expect("Unable to serialize"));
    }
}

fn draw_transpositions(ui: &mut egui::Ui, transpositions: &TranspositionMap) {
    ui.collapsing("Transpositions", |ui| {
        for (origin, (to, id, lift)) in transpositions.iter() {
            ui.label(format!("{origin:?} => {to:?}, {id}, {lift}"));
        }
    });
}

fn draw_core_msg(ui: &mut egui::Ui, msg: &CoreMessage<NodeIndex>) {
    ui.label(format!("Timestamp: {}", msg.timestamp));
    ui.label(format!("Origin Hash: {:?}", msg.origin_hash));
    ui.label(format!("Membership Hash: {:?}", msg.membership_hash));
    ui.label(format!("Unique Count: {}", msg.unique_count));
    if let Some(patch) = &msg.patch {
        let map = ItcMap::from_patch(patch.clone());
        draw_node_mapping(ui, &map);
    }
}

type MembershipPlotSeries = HashMap<u64, Vec<(f64, f64)>>;

/// Plots, for every distinct membership hash that has appeared in the (possibly
/// truncated) history, how many nodes currently carry that hash, over event time.
/// A converging simulation shows its hash groups merging into a single line that
/// climbs to the total node count.
fn draw_membership_hash_distribution_plot(
    ui: &mut Ui,
    cache: &mut Cached<MembershipPlotSeries>,
    sim: &Sim<SimulatedPollinationNode>,
) {
    let node_count = sim.nodes().count();
    let series = cache.get(|| {
        let history = sim.history();

        // Event time of the first record still retained in the (possibly truncated) history.
        let start_time = history.time() - history.len() as u64;

        // Replay history, tracking each node's latest known membership hash so we can
        // derive, at every state change, how many nodes currently belong to each group.
        let mut latest: HashMap<NodeIndex, u64> = HashMap::new();
        let mut counts: HashMap<u64, usize> = HashMap::new();
        let mut series: MembershipPlotSeries = HashMap::new();

        for (offset, record) in history.records_iter().enumerate() {
            let HistoricalRecord::NodeEvent(node_record) = record else {
                continue;
            };

            let new_hash = node_record.snapshot.membership_hash().u64();
            let old_hash = latest.insert(node_record.id, new_hash);
            if old_hash == Some(new_hash) {
                continue;
            }

            let event_time = (start_time + offset as u64) as f64;

            if let Some(old_hash) = old_hash {
                let count = counts.entry(old_hash).or_insert(0);
                *count -= 1;
                series
                    .entry(old_hash)
                    .or_default()
                    .push((event_time, *count as f64));
            }

            let count = counts.entry(new_hash).or_insert(0);
            *count += 1;
            series
                .entry(new_hash)
                .or_default()
                .push((event_time, *count as f64));
        }
        series
    });

    ui.label("Membership Hash Distribution");

    if series.is_empty() {
        ui.label("No history yet.");
        return;
    }

    let mut hashes: Vec<u64> = series.keys().copied().collect();
    hashes.sort_unstable();

    Plot::new("membership_hash_distribution")
        .min_size((200.0, 200.0).into())
        //.height(200.0)
        //.width(200.0)
        //.legend(Legend::default())
        .include_y(0.0)
        .include_y(node_count as f64)
        .show_crosshair(true)
        .grid_fade(1.0)
        .x_axis_label("Event Time")
        .y_axis_label("Node Count")
        .label_formatter(|pos| match pos {
            HoverPosition::NearDataPoint {
                plot_name,
                position,
                ..
            } if !plot_name.is_empty() => Some(format!("{}: {}", plot_name, position.y)),
            _ => None,
        })
        .show(ui, |plot_ui| {
            for hash in hashes {
                let points: Vec<[f64; 2]> = series[&hash].iter().map(|&p| p.into()).collect();
                let line = Line::new(format!("{hash}"), PlotPoints::new(points))
                    .color(hashable_to_color(hash));
                plot_ui.line(line);
            }
        });
}

type OriginPlotSeries = HashMap<u64, Vec<(f64, f64)>>;

fn draw_origin_hash_distribution_plot(
    ui: &mut Ui,
    cache: &mut Cached<OriginPlotSeries>,
    sim: &Sim<SimulatedPollinationNode>,
) {
    let node_count = sim.nodes().count();
    let series = cache.get(|| {
        let history = sim.history();

        // Event time of the first record still retained in the (possibly truncated) history.
        let start_time = history.time() - history.len() as u64;

        // Replay history, tracking each node's latest known membership hash so we can
        // derive, at every state change, how many nodes currently belong to each group.
        let mut latest: HashMap<NodeIndex, u64> = HashMap::new();
        let mut counts: HashMap<u64, usize> = HashMap::new();
        let mut series: OriginPlotSeries = HashMap::new();

        for (offset, record) in history.records_iter().enumerate() {
            let HistoricalRecord::NodeEvent(node_record) = record else {
                continue;
            };

            let new_hash = node_record.snapshot.origin_hash().u64();
            let old_hash = latest.insert(node_record.id, new_hash);
            if old_hash == Some(new_hash) {
                continue;
            }

            let event_time = (start_time + offset as u64) as f64;

            if let Some(old_hash) = old_hash {
                let count = counts.entry(old_hash).or_insert(0);
                *count -= 1;
                series
                    .entry(old_hash)
                    .or_default()
                    .push((event_time, *count as f64));
            }

            let count = counts.entry(new_hash).or_insert(0);
            *count += 1;
            series
                .entry(new_hash)
                .or_default()
                .push((event_time, *count as f64));
        }
        series
    });

    ui.label("Origin Hash Distribution");

    if series.is_empty() {
        ui.label("No history yet.");
        return;
    }

    let mut hashes: Vec<u64> = series.keys().copied().collect();
    hashes.sort_unstable();

    Plot::new("origin_hash_distribution")
        .min_size((200.0, 200.0).into())
        //.width(200.0)
        //.legend(Legend::default())
        .include_y(0.0)
        .include_y(node_count as f64)
        .show_crosshair(true)
        .grid_fade(1.0)
        .x_axis_label("Event Time")
        .y_axis_label("Node Count")
        .label_formatter(|pos| match pos {
            HoverPosition::NearDataPoint {
                plot_name,
                position,
                ..
            } if !plot_name.is_empty() => Some(format!("{}: {}", plot_name, position.y)),
            _ => None,
        })
        .show(ui, |plot_ui| {
            for hash in hashes {
                let points: Vec<[f64; 2]> = series[&hash].iter().map(|&p| p.into()).collect();
                let line = Line::new(format!("{hash}"), PlotPoints::new(points))
                    .color(hashable_to_color(hash));
                plot_ui.line(line);
            }
        });
}
