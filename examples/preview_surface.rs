//! Interactive preview for the evolved Design B liquid-glass Aries surface:
//! Orb -> Pill -> Panel + Aries Cursor preview.
//! Sample data ONLY — never touches the control core, permissions, or real desktop.
//!
//! Run:
//!   cargo run --example preview_surface
//!   cargo run --example preview_surface -- --dark --form orb
//!   cargo run --example preview_surface -- --form panel --state acting --full

use std::time::Duration;

use aries::ui::{
    AriesSurfacePreviewWindow, SurfaceForm, SurfaceState,
    surface_preview::{SURFACE_SAMPLES, sample_for},
};
use slint::{ComponentHandle, Timer, TimerMode};

fn apply_sample(ui: &AriesSurfacePreviewWindow, state: SurfaceState) {
    let s = sample_for(state);
    ui.set_state(s.state);
    ui.set_prompt_text(s.prompt.into());
    ui.set_status_title(s.title.into());
    ui.set_status_detail(s.detail.into());
    ui.set_model_is_local(s.local);
    ui.set_model_label(s.model.into());
    ui.set_cursor_clicking(s.cursor_clicking);
    ui.set_cursor_typing(s.cursor_typing);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dark = args.iter().any(|a| a == "--dark");
    let full = args.iter().any(|a| a == "--full");

    let form_arg = args
        .windows(2)
        .find(|w| w[0] == "--form")
        .map(|w| w[1].to_ascii_lowercase())
        .unwrap_or_else(|| "pill".into());
    let initial_form = match form_arg.as_str() {
        "orb" => SurfaceForm::Orb,
        "panel" => SurfaceForm::Panel,
        _ => SurfaceForm::Pill,
    };

    let state_arg = args
        .windows(2)
        .find(|w| w[0] == "--state")
        .map(|w| w[1].to_ascii_lowercase())
        .unwrap_or_else(|| "idle".into());
    let initial_state = SURFACE_SAMPLES
        .iter()
        .find(|s| s.slug == state_arg)
        .map(|s| s.state)
        .unwrap_or(SurfaceState::Idle);

    let ui = AriesSurfacePreviewWindow::new()?;
    ui.set_dark_mode(dark);
    ui.set_full_mode(full);
    ui.set_form(initial_form);
    apply_sample(&ui, initial_state);

    let ui_weak = ui.as_weak();
    ui.on_pick_form(move |form| {
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_form(form);
        }
    });

    let ui_weak = ui.as_weak();
    ui.on_pick_state(move |state| {
        if let Some(ui) = ui_weak.upgrade() {
            apply_sample(&ui, state);
            // Move preview cursor smoothly to simulate glide toward target button
            match state {
                SurfaceState::Planning => {
                    ui.set_cursor_x(460.0);
                    ui.set_cursor_y(370.0);
                }
                SurfaceState::Acting => {
                    ui.set_cursor_x(618.0);
                    ui.set_cursor_y(417.0);
                }
                SurfaceState::Typing => {
                    ui.set_cursor_x(410.0);
                    ui.set_cursor_y(390.0);
                }
                _ => {}
            }
        }
    });

    let ui_weak = ui.as_weak();
    let timer = Timer::default();
    ui.on_trigger_cursor_demo(move || {
        if let Some(ui) = ui_weak.upgrade() {
            let toggle = ui.get_cursor_x() > 540.0;
            ui.set_cursor_x(if toggle { 420.0 } else { 618.0 });
            ui.set_cursor_y(if toggle { 380.0 } else { 417.0 });
            ui.set_cursor_clicking(!toggle);
        }
    });

    // Optional gentle cursor pulse only when user is actively viewing Acting state
    let ui_weak = ui.as_weak();
    timer.start(TimerMode::Repeated, Duration::from_millis(1200), move || {
        if let Some(ui) = ui_weak.upgrade()
            && ui.get_show_cursor()
            && ui.get_state() == SurfaceState::Acting
        {
            ui.set_cursor_clicking(!ui.get_cursor_clicking());
        }
    });

    println!("Aries Liquid Glass Preview (sample data only — controls nothing).");
    println!("Hover Orb -> Pill, drag Orb, click Expand -> Panel, press Esc to step back one form.");
    ui.run()?;
    Ok(())
}
