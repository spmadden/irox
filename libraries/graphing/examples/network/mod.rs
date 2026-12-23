// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

//! Render the complete fixture immediately. Run the same FDP forces as the
//! smaller examples on demand, independently of the rendering frame rate.

mod simulation;
#[cfg(test)]
pub mod tests;

use self::simulation::{Timings, Worker};
use egui::emath::TSTransform;
use egui::{vec2, Button, CentralPanel, Rect, Ui, ViewportBuilder};
use irox_egui_extras::eframe;
use irox_egui_extras::fonts::{load_fonts, FontSet};
use irox_egui_extras::toolframe::{ToolApp, ToolFrame, ToolFrameOptions};
use irox_geometry::network_fixtures::Network;
use irox_graphing::egui::renderer::{DefaultNodeRenderer, DEFAULT_NODE_RENDERER};
use irox_graphing::egui::search::{SearchResult, SearchWidget};
use irox_graphing::egui::FDPSimulationWidget;
use std::sync::Arc;

struct NetworkApp {
    widget: FDPSimulationWidget,
    search: SearchWidget,
    bounds: Rect,
    spacing: u32,
    network: Arc<Network>,
    worker: Option<Worker>,
    running: bool,
    timings: Timings,
    error: Option<String>,
}

impl NetworkApp {
    fn new(network: Network) -> Result<Self, String> {
        let (widget, bounds) = simulation::widget(&network)?;
        Ok(Self {
            widget,
            search: SearchWidget::new(),
            bounds,
            spacing: 1,
            network: Arc::new(network),
            worker: None,
            running: false,
            timings: Timings::default(),
            error: None,
        })
    }

    // The stock renderer scales symbols as well as distances when zooming.
    // Change the distance between centers independently, preserving the view.
    // Powers of two let us get back to the exact fixture coordinates.
    fn set_spacing(&mut self, spacing: u32) {
        let ratio = f64::from(spacing) / f64::from(self.spacing);
        for node in self.widget.sim.working_nodes.values_mut() {
            node.current_position *= ratio;
        }
        self.widget.panel.transform.scaling /= ratio as f32;
        self.spacing = spacing;
    }

    fn fit(&self, area: Rect) -> TSTransform {
        let size = area.shrink(32.0).size();
        let scale = (size.x / self.bounds.width())
            .min(size.y / self.bounds.height())
            .max(0.01);
        TSTransform::new(
            area.center().to_vec2() - self.bounds.center().to_vec2() * scale,
            scale / self.spacing as f32,
        )
    }

    fn reset(&mut self) -> Result<(), String> {
        self.worker = None;
        self.running = false;
        self.timings = Timings::default();
        self.error = None;
        self.bounds =
            simulation::set_positions(&mut self.widget.sim, &self.network.positions, self.spacing)?;
        Ok(())
    }

    fn request_tick(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let worker = match &mut self.worker {
            Some(worker) => worker,
            None => self.worker.insert(Worker::new(self.network.clone())?),
        };
        worker.request(ctx)
    }

    fn poll_tick(&mut self) -> Result<(), String> {
        if let Some(worker) = &mut self.worker {
            if let Some(layout) = worker.poll()? {
                self.bounds = simulation::set_positions(
                    &mut self.widget.sim,
                    &layout.positions,
                    self.spacing,
                )?;
                self.timings = layout.timings;
                if self.timings.done {
                    self.running = false;
                }
            }
        }
        Ok(())
    }

    fn controls(&mut self, ui: &mut Ui) -> Result<bool, String> {
        self.poll_tick()?;
        let pending = self.worker.as_ref().is_some_and(Worker::pending);
        let ready = self.error.is_none() && !self.timings.done;
        let label = if self.running { "Pause" } else { "Run FDP" };
        if ui.add_enabled(ready, Button::new(label)).clicked() {
            self.running = !self.running;
        }
        let step = ui
            .add_enabled(ready && !pending && !self.running, Button::new("Step"))
            .clicked();
        if ui.add_enabled(!pending, Button::new("Reset")).clicked() {
            self.reset()?;
            return Ok(true);
        }
        if (self.running || step) && !pending {
            self.request_tick(ui.ctx())?;
        }
        if self.worker.as_ref().is_some_and(Worker::pending) {
            ui.spinner();
            if !self.running {
                ui.label("Finishing tick");
            }
        } else if self.timings.done {
            ui.label("Complete");
        }
        if self.timings.tick > 0 {
            ui.label(self.timings.summary());
        }
        Ok(false)
    }

    fn show(&mut self, ui: &mut Ui) {
        let mut fit = false;
        ui.horizontal_wrapped(|ui| {
            fit = ui.button("Fit").clicked();
            if ui.checkbox(&mut self.widget.draw_id, "Node IDs").changed() {
                self.widget.node_renderer = if self.widget.draw_id {
                    Box::new(|_| &DEFAULT_NODE_RENDERER)
                } else {
                    Box::new(|_| &DefaultNodeRenderer { draw_id: false })
                };
            }
            ui.separator();
            ui.label("Search");
            self.search.show(ui);
            ui.separator();
            ui.label("Spacing");
            let mut spacing = self.spacing;
            for factor in [1, 4, 16, 64, 128] {
                ui.selectable_value(&mut spacing, factor, format!("{factor}x"));
            }
            if spacing != self.spacing {
                self.set_spacing(spacing);
            }
        });
        ui.horizontal_wrapped(|ui| {
            match self.controls(ui) {
                Ok(reset) => fit |= reset,
                Err(err) => {
                    self.running = false;
                    self.worker = None;
                    self.error = Some(err);
                }
            }
            if let Some(err) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, err);
            }
        });
        let area = ui.available_rect_before_wrap();
        let initial = self.fit(area);
        let panel = &mut self.widget.panel;
        panel.initial_transform = initial;
        if fit || panel.last_window_area != Some(area) {
            // The widget paints in screen coordinates. Include the panel's
            // origin and avoid applying the initial half-window offset twice.
            panel.transform = initial;
            panel.last_window_area = Some(area);
        }

        if !self.search.operation_result.is_empty() {
            if let Ok(mut graph) = self.widget.sim.graph.try_borrow_mut() {
                self.search.process(&mut graph);
            } else {
                ui.ctx().request_repaint();
                return;
            }
            self.search
                .results
                .sort_unstable_by_key(|id| id.int_value());
            for result in self.search.operation_result.drain(..) {
                if let SearchResult::SelectedNode(id) = result {
                    self.widget.sim.node(&id, |working| {
                        let p = working.current_position;
                        let zoom = panel.transform.scaling.max(4.0);
                        panel.transform = TSTransform::new(
                            area.center().to_vec2() - vec2(p.vx as f32, p.vy as f32) * zoom,
                            zoom,
                        );
                    });
                }
            }
        }

        ui.set_clip_rect(ui.clip_rect().intersect(area));
        self.widget.show(ui);
    }
}

impl eframe::App for NetworkApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        CentralPanel::default().show(ui, |ui| self.show(ui));
    }
}

impl ToolApp for NetworkApp {
    fn bottom_bar(&mut self, ui: &mut Ui) {
        let Ok(graph) = self.widget.sim.graph.try_borrow() else {
            return;
        };
        ui.separator();
        ui.label(format!(
            "{} nodes   {} links",
            graph.nodes.len(),
            graph.edges.len()
        ));
        ui.separator();
        ui.label(format!("Zoom {:.2}x", self.widget.panel.transform.scaling));
    }
}

pub fn run(title: &'static str, network: Network) -> Result<(), String> {
    irox_log::init_console_level(irox_log::log::Level::Info);
    let mut args = std::env::args_os().skip(1);
    let usage =
        "Expected --fdp for live playback or --ticks N for a positive number of headless ticks";
    let running = match (args.next(), args.next(), args.next()) {
        (None, None, None) => false,
        (Some(flag), None, None) if flag == "--fdp" => true,
        (Some(flag), Some(count), None) if flag == "--ticks" => {
            let ticks = count
                .to_str()
                .and_then(|arg| arg.parse::<u32>().ok())
                .filter(|n| *n > 0)
                .ok_or(usage)?;
            return simulation::measure(title, &network, ticks);
        }
        _ => return Err(usage.into()),
    };
    let mut app = NetworkApp::new(network)?;
    app.running = running;
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default().with_inner_size(vec2(1200., 860.)),
        ..Default::default()
    };
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            load_fonts(
                FontSet {
                    noto_emoji: true,
                    ..FontSet::basics()
                },
                &cc.egui_ctx,
            );
            Ok(Box::new(ToolFrame::new_opts(
                cc,
                Box::new(app),
                ToolFrameOptions {
                    show_rendering_stats: true,
                    full_speed: true,
                    enable_memory_ui: true,
                    enable_inspection_ui: true,
                    enable_settings_ui: true,
                    enable_texture_ui: true,
                    ..Default::default()
                },
            )))
        }),
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
pub fn check(
    network: Network,
    nodes: usize,
    edges: usize,
    role: &str,
    matches: usize,
) -> Result<(), String> {
    use egui::pos2;
    use irox_graphing::egui::renderer::DEFAULT_EDGE_RENDERER;
    use std::cell::Cell;
    use std::collections::HashSet;
    use std::rc::Rc;

    let positions = network.positions.clone();
    let mut app = NetworkApp::new(network)?;
    let check_counts = |stage: &str, node_count: usize, edge_count: usize| {
        if node_count != nodes || edge_count != edges {
            return Err(format!(
                "{stage} had {node_count} nodes and {edge_count} edges, expected {nodes} and {edges}"
            ));
        }
        Ok(())
    };
    {
        let graph = app
            .widget
            .sim
            .graph
            .try_borrow()
            .map_err(|err| err.to_string())?;
        check_counts("Graph", graph.nodes.len(), graph.edges.len())?;
    }
    let check_positions = |app: &NetworkApp| {
        let working = &app.widget.sim.working_nodes;
        if working.len() != nodes {
            return Err(format!(
                "Expected {nodes} working nodes, got {}",
                working.len()
            ));
        }
        for (id, node) in working {
            if positions.get(id.int_value() as usize) != Some(&node.current_position) {
                return Err(format!("Layout changed for node {id}"));
            }
        }
        Ok(())
    };
    check_positions(&app)?;

    // Providers also receive interaction callbacks. Count distinct IDs to
    // verify every node and link still reaches the renderer after zooming.
    let seen_nodes = Rc::new(Cell::new(HashSet::new()));
    let seen_edges = Rc::new(Cell::new(HashSet::new()));
    let count = seen_nodes.clone();
    app.widget.node_renderer = Box::new(move |node| {
        let mut seen = count.take();
        seen.insert(node.descriptor.id.clone());
        count.set(seen);
        &DEFAULT_NODE_RENDERER
    });
    let count = seen_edges.clone();
    app.widget.edge_renderer = Box::new(move |edge| {
        let mut seen = count.take();
        seen.insert(edge.id());
        count.set(seen);
        &DEFAULT_EDGE_RENDERER
    });

    let ctx = egui::Context::default();
    app.search
        .operation_result
        .push(SearchResult::QueryChanged(role.to_owned()));
    for spacing in [1, 128] {
        if spacing != 1 {
            app.set_spacing(spacing);
            let found = app.search.results.len();
            if found != matches {
                return Err(format!(
                    "Expected {matches} matches for {role}, got {found}"
                ));
            }
            let id = app
                .search
                .results
                .first()
                .ok_or("No network search results")?
                .clone();
            app.search
                .operation_result
                .push(SearchResult::SelectedNode(id));
        }
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Default::default(), vec2(1200., 860.))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            seen_nodes.set(HashSet::new());
            seen_edges.set(HashSet::new());
            app.show(ui);
        });
        // This headless frame has no GPU texture manager.
        output.textures_delta.clear();
        check_counts("Renderer", seen_nodes.take().len(), seen_edges.take().len())?;
        if app.widget.sim.params.tick != 0 || app.worker.is_some() {
            return Err("Simulation advanced while paused".into());
        }
    }
    let center = app
        .widget
        .panel
        .last_window_area
        .ok_or("Missing network panel bounds")?
        .center();
    let first = positions.first().ok_or("Missing network positions")?;
    let focused =
        app.widget.panel.transform * (pos2(first.vx as f32, first.vy as f32) * app.spacing as f32);
    let distance = center.distance(focused);
    if !distance.is_finite() || distance >= 0.5 {
        return Err(format!(
            "Search result was {distance} points from the panel center"
        ));
    }
    app.set_spacing(1);
    check_positions(&app)
}
