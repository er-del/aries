//! Offscreen screenshot renderer and sample state data for the evolved
//! liquid-glass 3-form Aries surface (Orb -> Pill -> Panel) + Aries cursor.
//! Uses sample data only and never touches the control core or desktop.

use std::{cell::RefCell, path::Path, rc::Rc};

use slint::{
    ComponentHandle,
    platform::{
        Platform, PlatformError, WindowAdapter,
        software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
    },
};

use super::{AriesSurfacePreviewWindow, SurfaceForm, SurfaceState};

thread_local! {
    static SURFACE_WIN: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

struct HeadlessPlatform {
    window: Rc<MinimalSoftwareWindow>,
}

impl Platform for HeadlessPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }
}

fn ensure_window() -> Rc<MinimalSoftwareWindow> {
    SURFACE_WIN.with(|slot| {
        if let Some(w) = slot.borrow().as_ref() {
            return w.clone();
        }
        let w = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        let _ = slint::platform::set_platform(Box::new(HeadlessPlatform { window: w.clone() }));
        *slot.borrow_mut() = Some(w.clone());
        w
    })
}

#[derive(Clone, Copy)]
pub struct SurfaceSample {
    pub slug: &'static str,
    pub state: SurfaceState,
    pub prompt: &'static str,
    pub title: &'static str,
    pub detail: &'static str,
    pub model: &'static str,
    pub local: bool,
    pub cursor_clicking: bool,
    pub cursor_typing: bool,
}

pub const SURFACE_SAMPLES: &[SurfaceSample] = &[
    SurfaceSample {
        slug: "idle",
        state: SurfaceState::Idle,
        prompt: "",
        title: "Ready",
        detail: "Ask Aries anything or press Esc to collapse.",
        model: "Gemini",
        local: false,
        cursor_clicking: false,
        cursor_typing: false,
    },
    SurfaceSample {
        slug: "typing",
        state: SurfaceState::Typing,
        prompt: "Summarize the open PDF and copy the action items",
        title: "Typing",
        detail: "Press Enter to run or Esc to step back.",
        model: "Gemini",
        local: false,
        cursor_clicking: false,
        cursor_typing: true,
    },
    SurfaceSample {
        slug: "planning",
        state: SurfaceState::Planning,
        prompt: "Draft a reply in Outlook for today's standup",
        title: "Planning",
        detail: "Reading the active window and choosing the next step…",
        model: "Gemini",
        local: false,
        cursor_clicking: false,
        cursor_typing: false,
    },
    SurfaceSample {
        slug: "acting",
        state: SurfaceState::Acting,
        prompt: "Click Export report in Excel",
        title: "Acting",
        detail: "Step 2 of 3 · Gliding to Target button",
        model: "Ollama · qwen",
        local: true,
        cursor_clicking: true,
        cursor_typing: false,
    },
    SurfaceSample {
        slug: "confirmation",
        state: SurfaceState::WaitingConfirmation,
        prompt: "Send invoice email to billing@example.com",
        title: "Confirm sending email (Ask mode)",
        detail: "Aries wants to click Send in Outlook to billing@example.com. Sensitive text stays hidden. Focus starts on Deny; Esc denies.",
        model: "Gemini",
        local: false,
        cursor_clicking: false,
        cursor_typing: false,
    },
    SurfaceSample {
        slug: "paused",
        state: SurfaceState::Paused,
        prompt: "Type weekly summary into Word",
        title: "Paused",
        detail: "Paused immediately on your mouse or keyboard input. Resume or stop when ready.",
        model: "Gemini",
        local: false,
        cursor_clicking: false,
        cursor_typing: false,
    },
    SurfaceSample {
        slug: "done",
        state: SurfaceState::Done,
        prompt: "Scroll down in Firefox",
        title: "Done",
        detail: "Completed in 42 ms · 0 model calls (instant command)",
        model: "Ollama · qwen",
        local: true,
        cursor_clicking: false,
        cursor_typing: false,
    },
    SurfaceSample {
        slug: "failed",
        state: SurfaceState::Failed,
        prompt: "Open Settings and switch theme",
        title: "Couldn't complete this step",
        detail: "The target button wasn't visible anymore. Bring the window to the front and try again — nothing was changed.",
        model: "Gemini",
        local: false,
        cursor_clicking: false,
        cursor_typing: false,
    },
    SurfaceSample {
        slug: "stopped",
        state: SurfaceState::Stopped,
        prompt: "Fill out quarterly spreadsheet",
        title: "Stopped",
        detail: "Stopped by Ctrl+Alt+S. All held keys and mouse buttons were released.",
        model: "Gemini",
        local: false,
        cursor_clicking: false,
        cursor_typing: false,
    },
];

pub fn sample_for(state: SurfaceState) -> &'static SurfaceSample {
    SURFACE_SAMPLES
        .iter()
        .find(|s| s.state == state)
        .unwrap_or(&SURFACE_SAMPLES[0])
}

pub fn render_surface_png(
    form: SurfaceForm,
    sample: &SurfaceSample,
    full_mode: bool,
    dark: bool,
    scale_factor: f32,
    out_path: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let window = ensure_window();

    let logical_w = 820u32;
    let logical_h = 540u32;
    let phys_w = (logical_w as f32 * scale_factor).round() as u32;
    let phys_h = (logical_h as f32 * scale_factor).round() as u32;

    window.set_size(slint::PhysicalSize::new(phys_w, phys_h));
    window.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor });

    let ui = AriesSurfacePreviewWindow::new()?;
    ui.set_form(form);
    ui.set_state(sample.state);
    ui.set_full_mode(full_mode);
    ui.set_dark_mode(dark);
    ui.set_model_is_local(sample.local);
    ui.set_model_label(sample.model.into());
    ui.set_prompt_text(sample.prompt.into());
    ui.set_status_title(sample.title.into());
    ui.set_status_detail(sample.detail.into());
    ui.set_cursor_clicking(sample.cursor_clicking);
    ui.set_cursor_typing(sample.cursor_typing);
    ui.set_show_cursor(matches!(
        sample.state,
        SurfaceState::Acting | SurfaceState::Planning | SurfaceState::Typing
    ));
    ui.set_cursor_x(618.0);
    ui.set_cursor_y(417.0);
    ui.show()?;

    let bg = if dark {
        PremultipliedRgbaColor {
            red: 0x10,
            green: 0x15,
            blue: 0x1f,
            alpha: 0xff,
        }
    } else {
        PremultipliedRgbaColor {
            red: 0xdf,
            green: 0xe8,
            blue: 0xf4,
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
    use std::path::PathBuf;

    #[test]
    fn render_liquid_glass_surface_screenshots() {
        let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("docs")
            .join("screenshots")
            .join("liquid_glass");

        let shots: &[(&str, SurfaceForm, &str, bool, f32)] = &[
            ("orb_idle", SurfaceForm::Orb, "idle", false, 1.0),
            ("orb_acting_full", SurfaceForm::Orb, "acting", true, 1.0),
            ("pill_idle", SurfaceForm::Pill, "idle", false, 1.0),
            ("pill_typing", SurfaceForm::Pill, "typing", false, 1.0),
            ("pill_acting", SurfaceForm::Pill, "acting", false, 1.0),
            ("pill_acting_150", SurfaceForm::Pill, "acting", false, 1.5),
            ("pill_confirmation", SurfaceForm::Pill, "confirmation", false, 1.0),
            ("pill_paused", SurfaceForm::Pill, "paused", false, 1.0),
            ("pill_done", SurfaceForm::Pill, "done", false, 1.0),
            ("pill_failed", SurfaceForm::Pill, "failed", false, 1.0),
            ("pill_stopped", SurfaceForm::Pill, "stopped", false, 1.0),
            ("pill_full_acting", SurfaceForm::Pill, "acting", true, 1.0),
            ("panel_idle", SurfaceForm::Panel, "idle", false, 1.0),
            ("panel_full_acting", SurfaceForm::Panel, "acting", true, 1.0),
            ("panel_confirmation", SurfaceForm::Panel, "confirmation", false, 1.0),
            ("panel_acting_150", SurfaceForm::Panel, "acting", false, 1.5),
        ];

        for dark in [false, true] {
            let theme = if dark { "dark" } else { "light" };
            for (name, form, slug, full, scale) in shots {
                let sample = SURFACE_SAMPLES.iter().find(|s| s.slug == *slug).unwrap();
                let path = out_dir.join(format!("{name}_{theme}.png"));
                render_surface_png(*form, sample, *full, dark, *scale, &path)
                    .expect("render liquid glass screenshot");
                assert!(path.exists());
            }
        }
    }
}
