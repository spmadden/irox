// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! The widget and the worker each own their Rc-backed graph. Only the
//! immutable fixture and completed layouts cross the thread boundary.

use egui::{pos2, Context, Rect};
use irox_geometry::network_fixtures::Network;
use irox_geometry::Vector;
use irox_graphing::egui::FDPSimulationWidget;
use irox_graphing::fdp::Simulation;
use irox_graphing::{Edge, EdgeDescriptor, Graph, Node};
use irox_log::log::info;
use irox_tools::identifier::Identifier;
use irox_units::units::duration::Duration;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::sync::Arc;
use std::time::Instant;

pub(super) fn widget(network: &Network) -> Result<(FDPSimulationWidget, Rect), String> {
    let mut graph = Graph::new();
    if network.positions.len() != network.roles.len() {
        return Err("Every network position needs a role".into());
    }
    for (index, role) in network.roles.iter().enumerate() {
        let mut node = Node::from_id(Identifier::Integer(index as u64));
        node.descriptor.description = Some(format!("{role} {index}"));
        graph.add_node(node.into())?;
    }
    for (index, &(left, right)) in network.edges.iter().enumerate() {
        if left >= network.positions.len() || right >= network.positions.len() {
            return Err(format!("Missing endpoint for network edge {index}"));
        }
        let edge = Edge::Undirected {
            descriptor: EdgeDescriptor(Identifier::Integer(index as u64).into()),
            left: Identifier::Integer(left as u64).into(),
            right: Identifier::Integer(right as u64).into(),
        };
        graph.add_edge(edge.into())?;
    }

    let mut widget = FDPSimulationWidget::new(Rc::new(RefCell::new(graph)));
    widget.play = false;
    // Populate the working nodes once, then seed them in fixture ID order.
    widget.sim.iter_nodes(|_, _, _| {});
    let bounds = set_positions(&mut widget.sim, &network.positions, 1)?;
    Ok((widget, bounds))
}

pub(super) fn set_positions(
    sim: &mut Simulation,
    positions: &[Vector<f64>],
    spacing: u32,
) -> Result<Rect, String> {
    let mut bounds = Rect::NOTHING;
    for node in sim.working_nodes.values_mut() {
        let id = &node.node;
        let position = positions
            .get(id.int_value() as usize)
            .ok_or_else(|| format!("Missing position for network node {id}"))?;
        node.current_position = *position * f64::from(spacing);
        bounds.extend_with(pos2(position.vx as f32, position.vy as f32));
    }
    Ok(bounds)
}

#[derive(Default, Clone, Copy)]
pub(super) struct Timings {
    pub tick: u64,
    pub done: bool,
    last: Duration,
    total: Duration,
}

impl Timings {
    fn advance(&mut self, sim: &mut Simulation) -> Result<(), String> {
        let start = Instant::now();
        sim.tick();
        self.last = start.elapsed().into();
        self.total += self.last;
        self.tick = sim.params.tick;
        self.done = sim.is_done();
        for (id, node) in &sim.working_nodes {
            let p = node.current_position;
            if !p.vx.is_finite() || !p.vy.is_finite() {
                return Err(format!(
                    "Non-finite position for node {id} at tick {}",
                    self.tick
                ));
            }
        }
        Ok(())
    }

    pub fn summary(&self) -> String {
        format!(
            "Tick {}   {:.2} ms last   {:.2} ms/tick mean   {:.2} s total",
            self.tick,
            self.last.as_millis_f64(),
            self.total.as_millis_f64() / self.tick.max(1) as f64,
            self.total.as_seconds_f64(),
        )
    }
}

pub(super) fn measure(title: &str, network: &Network, ticks: u32) -> Result<(), String> {
    let mut sim = widget(network)?.0.sim;
    info!(
        "{title}   {} nodes   {} links",
        network.positions.len(),
        network.edges.len()
    );
    let mut timings = Timings::default();
    for _ in 0..ticks {
        timings.advance(&mut sim)?;
        info!("{}", timings.summary());
        if timings.done {
            break;
        }
    }
    Ok(())
}

pub(super) struct Layout {
    pub positions: Vec<Vector<f64>>,
    pub timings: Timings,
}

pub(super) struct Worker {
    requests: SyncSender<Context>,
    layouts: Receiver<Result<Layout, String>>,
    pending: bool,
}

impl Worker {
    pub fn new(network: Arc<Network>) -> Result<Self, String> {
        let (requests, steps) = sync_channel::<Context>(1);
        let (updates, layouts) = sync_channel(1);
        std::thread::Builder::new()
            .name("network-fdp".into())
            .spawn(move || {
                let mut sim = widget(&network).map(|(widget, _)| widget.sim);
                let mut timings = Timings::default();
                for ctx in steps {
                    let result = match &mut sim {
                        Ok(sim) => Self::step(sim, &mut timings),
                        Err(err) => Err(err.clone()),
                    };
                    let finished = result.is_err() || timings.done;
                    if updates.send(result).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                    if finished {
                        break;
                    }
                }
            })
            .map_err(|err| err.to_string())?;
        Ok(Self {
            requests,
            layouts,
            pending: false,
        })
    }

    fn step(sim: &mut Simulation, timings: &mut Timings) -> Result<Layout, String> {
        timings.advance(sim)?;
        // Map iteration order can differ between the worker and the display.
        let mut positions = vec![Vector::ZERO; sim.working_nodes.len()];
        for (id, node) in &sim.working_nodes {
            let slot = positions
                .get_mut(id.int_value() as usize)
                .ok_or_else(|| format!("Invalid network node {id}"))?;
            *slot = node.current_position;
        }
        Ok(Layout {
            positions,
            timings: *timings,
        })
    }

    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn request(&mut self, ctx: &Context) -> Result<(), String> {
        if !self.pending {
            self.requests
                .try_send(ctx.clone())
                .map_err(|err| err.to_string())?;
            self.pending = true;
        }
        Ok(())
    }

    pub fn poll(&mut self) -> Result<Option<Layout>, String> {
        if !self.pending {
            return Ok(None);
        }
        match self.layouts.try_recv() {
            Err(TryRecvError::Empty) => Ok(None),
            result => {
                self.pending = false;
                result.map_err(|err| err.to_string())?.map(Some)
            }
        }
    }
}
