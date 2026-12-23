// SPDX-License-Identifier: MIT
// Copyright 2026 IROX Contributors
//

use super::{NetworkApp, Worker};
use egui::{vec2, Context, Event, FullOutput, PointerButton, RawInput, Rect, Shape};
use irox_geometry::network_fixtures::Network;
use irox_geometry::Vector;
use irox_units::units::duration::Duration;
use std::time::Instant;

fn frame(app: &mut NetworkApp, ctx: &Context, events: Vec<Event>) -> FullOutput {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Default::default(), vec2(1200., 860.))),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| app.show(ui));
    output.textures_delta.clear();
    output
}

fn click(app: &mut NetworkApp, ctx: &Context, label: &str) -> Result<(), String> {
    let output = frame(app, ctx, vec![]);
    let pos = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .ok_or_else(|| format!("Missing button {label}"))?;
    let button = |pressed| Event::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers: egui::Modifiers::NONE,
    };
    frame(
        app,
        ctx,
        vec![Event::PointerMoved(pos), button(true), button(false)],
    );
    Ok(())
}

fn finish_tick(app: &mut NetworkApp) -> Result<(), String> {
    let start = Instant::now();
    while app.worker.as_ref().is_some_and(Worker::pending) {
        if Duration::from(start.elapsed()).as_seconds() >= 120 {
            return Err("Timed out waiting for the FDP worker".into());
        }
        std::thread::sleep(Duration::from_millis(2).into());
        app.poll_tick()?;
    }
    if let Some(err) = &app.error {
        return Err(err.clone());
    }
    Ok(())
}

fn pair() -> Network {
    Network {
        positions: vec![Vector::new(-50., -50.), Vector::new(50., 50.)],
        roles: vec!["left", "right"],
        edges: vec![(0, 1)],
    }
}

#[test]
fn worker_failure_preserves_the_last_layout() -> Result<(), String> {
    let ctx = Context::default();
    let mut app = NetworkApp::new(pair())?;
    let initial = app.bounds;
    // Give only the worker a broken fixture so the viewer can still render.
    let mut invalid = pair();
    invalid.roles.clear();
    app.worker = Some(Worker::new(invalid.into())?);
    app.running = true;
    for _ in 0..1_000 {
        frame(&mut app, &ctx, vec![]);
        if app.error.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2).into());
    }
    if app.error.is_none() || app.running || app.worker.is_some() || app.bounds != initial {
        return Err("Worker failure did not pause on the last valid layout".into());
    }
    click(&mut app, &ctx, "Reset")?;
    click(&mut app, &ctx, "Step")?;
    finish_tick(&mut app)?;
    if app.timings.tick != 1 {
        return Err("Reset did not allow a new worker to advance".into());
    }
    Ok(())
}

#[test]
fn playback() -> Result<(), String> {
    let ctx = Context::default();
    let mut app = NetworkApp::new(pair())?;
    let initial = app.bounds;
    click(&mut app, &ctx, "Run FDP")?;
    if !app.running || app.worker.is_none() {
        return Err("Run did not start the simulation".into());
    }
    click(&mut app, &ctx, "Pause")?;
    finish_tick(&mut app)?;
    let paused = app.timings.tick;
    frame(&mut app, &ctx, vec![]);
    if app.running || paused == 0 || app.worker.as_ref().is_some_and(Worker::pending) {
        return Err("Pause queued another tick".into());
    }
    click(&mut app, &ctx, "Step")?;
    finish_tick(&mut app)?;
    if app.timings.tick != paused.saturating_add(1) {
        return Err("Step did not resume for exactly one tick".into());
    }
    click(&mut app, &ctx, "Reset")?;
    if app.worker.is_some() || app.timings.tick != 0 || app.bounds != initial {
        return Err("Reset did not restore the original layout".into());
    }
    check_fdp(pair())
}

pub fn check_fdp(network: Network) -> Result<(), String> {
    let ctx = Context::default();
    let mut app = NetworkApp::new(network)?;
    let initial = app.bounds;
    click(&mut app, &ctx, "Step")?;
    // Changing spacing while a result is in flight must only affect display.
    app.set_spacing(128);
    finish_tick(&mut app)?;
    frame(&mut app, &ctx, vec![]);
    if app.timings.tick != 1 || app.running || app.widget.sim.params.tick != 0 {
        return Err("Expected one worker tick and no rendering-thread ticks".into());
    }
    let nodes = &app.widget.sim.working_nodes;
    if nodes.len() != app.network.positions.len()
        || app.widget.sim.working_edges.len() != app.network.edges.len()
        || app.bounds == initial
    {
        return Err("FDP did not update the complete graph".into());
    }
    let mut bounds = Rect::NOTHING;
    for (_, node) in nodes {
        let position = node.current_position / 128.;
        let p = egui::pos2(position.vx as f32, position.vy as f32);
        if !p.is_finite() {
            return Err("Non-finite displayed position".into());
        }
        bounds.extend_with(p);
    }
    if bounds != app.bounds {
        return Err("Fit does not match the displayed FDP layout".into());
    }
    app.reset()?;
    app.set_spacing(1);
    for (id, node) in &app.widget.sim.working_nodes {
        if app.network.positions.get(id.int_value() as usize) != Some(&node.current_position) {
            return Err(format!("Reset did not restore node {id}"));
        }
    }
    Ok(())
}
