//! Offscreen software rendering helper for Aries Slint UI screenshots.
//! Used by UI review tests to capture every state in light/dark at 100% and 150% DPI.

use std::{cell::RefCell, path::Path, rc::Rc};

use slint::{
    ComponentHandle,
    platform::{
        Platform, PlatformError, WindowAdapter,
        software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
    },
};

use super::{CommandBarViewModel, CommandBarWindow};

thread_local! {
    static OFFSCREEN_WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

struct HeadlessPlatform {
    window: Rc<MinimalSoftwareWindow>,
}

impl Platform for HeadlessPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }
}

fn ensure_offscreen_window() -> Rc<MinimalSoftwareWindow> {
    OFFSCREEN_WINDOW.with(|slot| {
        if let Some(win) = slot.borrow().as_ref() {
            return win.clone();
        }
        let win = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        let _ = slint::platform::set_platform(Box::new(HeadlessPlatform {
            window: win.clone(),
        }));
        *slot.borrow_mut() = Some(win.clone());
        win
    })
}

/// Render a single `CommandBarViewModel` at `logical_w x logical_h` with `scale_factor`
/// and save it as a PNG at `out_path`.
pub fn render_command_bar_png(
    model: &CommandBarViewModel,
    scale_factor: f32,
    out_path: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let window = ensure_offscreen_window();

    let logical_w = 640u32;
    let logical_h = if model.mic_state.is_wave_active() {
        162u32
    } else {
        120u32
    };
    let phys_w = (logical_w as f32 * scale_factor).round() as u32;
    let phys_h = (logical_h as f32 * scale_factor).round() as u32;

    window.set_size(slint::PhysicalSize::new(phys_w, phys_h));
    window.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor });

    let ui = CommandBarWindow::new()?;
    model.apply_to(&ui);
    ui.show()?;

    // Draw into a premultiplied RGBA8 buffer on a solid backing matching the theme window color.
    let bg = if model.dark_mode {
        PremultipliedRgbaColor {
            red: 0x20,
            green: 0x20,
            blue: 0x20,
            alpha: 0xff,
        }
    } else {
        PremultipliedRgbaColor {
            red: 0xf3,
            green: 0xf3,
            blue: 0xf3,
            alpha: 0xff,
        }
    };
    let mut pixels = vec![bg; (phys_w * phys_h) as usize];

    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, phys_w as usize);
    });

    let mut rgba = Vec::with_capacity((phys_w * phys_h * 4) as usize);
    for p in pixels {
        rgba.extend_from_slice(&[p.red, p.green, p.blue, 255]);
    }
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    image::save_buffer(out_path, &rgba, phys_w, phys_h, image::ColorType::Rgba8)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::BarPhase;
    use std::path::PathBuf;

    #[test]
    fn render_all_command_bar_states_to_screenshots() {
        let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("docs")
            .join("screenshots")
            .join("command_bar");

        let states: Vec<(&str, BarPhase, &str, &str, bool, bool)> = vec![
            (
                "idle",
                BarPhase::Idle,
                "",
                "Type a task and press Enter. Press Esc to close.",
                false,
                false,
            ),
            (
                "planning",
                BarPhase::Planning,
                "Open Notepad and write today's standup notes",
                "Observing the active window and planning the next step…",
                false,
                false,
            ),
            (
                "acting",
                BarPhase::Acting,
                "Reply to Sarah's message in Slack",
                "Step 2 of 3: Clicking the message box in Slack",
                true,
                false,
            ),
            (
                "waiting_confirmation",
                BarPhase::WaitingConfirmation,
                "Send invoice email to billing@example.com",
                "Waiting for your approval to send an email (Ask mode)",
                false,
                false,
            ),
            (
                "done",
                BarPhase::Done,
                "Scroll down in Firefox",
                "Completed in 42 ms · 0 model calls (instant command)",
                true,
                false,
            ),
            (
                "failed",
                BarPhase::Failed,
                "Click Export report",
                "Could not find the Export button. Make sure the window is visible and try again.",
                false,
                false,
            ),
            (
                "stopped",
                BarPhase::Stopped,
                "Fill out the quarterly spreadsheet",
                "Stopped by Alt+S. All held keys and mouse buttons were released.",
                false,
                false,
            ),
            (
                "paused",
                BarPhase::Paused,
                "Type summary into Word",
                "Paused because you moved the mouse or pressed a key. Resume or stop when ready.",
                false,
                false,
            ),
            (
                "full_mode_acting",
                BarPhase::Acting,
                "Install helper update from winget",
                "Full mode is active. Press Alt+S or Esc to stop immediately.",
                false,
                true,
            ),
        ];

        for dark in [false, true] {
            let theme = if dark { "dark" } else { "light" };
            for (name, phase, prompt, detail, local, full) in &states {
                let model = CommandBarViewModel {
                    prompt_text: (*prompt).into(),
                    phase: *phase,
                    status_detail: (*detail).into(),
                    active_model: if *local {
                        "Ollama · qwen2.5-vl".into()
                    } else {
                        "Gemini 2.5 Flash".into()
                    },
                    model_is_local: *local,
                    full_mode_active: *full,
                    dark_mode: dark,
                    ..Default::default()
                };
                let path = out_dir.join(format!("{name}_{theme}_100.png"));
                render_command_bar_png(&model, 1.0, &path).expect("render 100%");
                assert!(path.exists());
            }
            // Capture 150% DPI checks for key states in both light and dark
            for (name, phase, prompt, detail, local, full) in [
                &states[0], // idle
                &states[2], // acting
                &states[8], // full_mode_acting
            ] {
                let model = CommandBarViewModel {
                    prompt_text: (*prompt).into(),
                    phase: *phase,
                    status_detail: (*detail).into(),
                    active_model: if *local {
                        "Ollama · qwen2.5-vl".into()
                    } else {
                        "Gemini 2.5 Flash".into()
                    },
                    model_is_local: *local,
                    full_mode_active: *full,
                    dark_mode: dark,
                    ..Default::default()
                };
                let path = out_dir.join(format!("{name}_{theme}_150.png"));
                render_command_bar_png(&model, 1.5, &path).expect("render 150%");
                assert!(path.exists());
            }

            // Capture live waveform & voice error states
            let wave_model = CommandBarViewModel {
                phase: BarPhase::Idle,
                status_detail: "Listening on default microphone".into(),
                active_model: "Ollama · qwen2.5".into(),
                model_is_local: true,
                dark_mode: dark,
                mic_state: crate::ui::state::MicState::Listening,
                voice_level: 0.72,
                wave_bands: [
                    0.18, 0.25, 0.38, 0.52, 0.68, 0.80, 0.92, 1.0,
                    0.96, 0.86, 0.72, 0.56, 0.42, 0.30, 0.22, 0.16,
                ],
                heard_sure: "open the".into(),
                heard_unsure: "browser".into(),
                ..Default::default()
            };
            let wave_path = out_dir.join(format!("listening_waveform_{theme}_100.png"));
            render_command_bar_png(&wave_model, 1.0, &wave_path).expect("render waveform");
            assert!(wave_path.exists());

            let err_model = CommandBarViewModel {
                phase: BarPhase::Failed,
                status_detail: "Local STT endpoint unreachable at 127.0.0.1:8000".into(),
                active_model: "Ollama · qwen2.5".into(),
                model_is_local: true,
                dark_mode: dark,
                mic_state: crate::ui::state::MicState::Error,
                ..Default::default()
            };
            let err_path = out_dir.join(format!("voice_error_{theme}_100.png"));
            render_command_bar_png(&err_model, 1.0, &err_path).expect("render voice error");
            assert!(err_path.exists());
        }
    }
}
