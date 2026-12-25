//! Offscreen screenshot renderer for the 3 candidate Slint command bar designs.
//! Previews use sample data only and never touch the control core or desktop.

use std::{cell::RefCell, path::Path, rc::Rc};

use slint::{
    ComponentHandle,
    platform::{
        Platform, PlatformError, WindowAdapter,
        software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
    },
};

use super::{BarDesign, CommandBarPreview, PreviewState};

thread_local! {
    static PREVIEW_WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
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
    PREVIEW_WINDOW.with(|slot| {
        if let Some(w) = slot.borrow().as_ref() {
            return w.clone();
        }
        let w = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        let _ = slint::platform::set_platform(Box::new(HeadlessPlatform { window: w.clone() }));
        *slot.borrow_mut() = Some(w.clone());
        w
    })
}

/// Sample data row for one preview state.
#[derive(Clone, Copy)]
pub struct SampleState {
    pub slug: &'static str,
    pub state: PreviewState,
    pub prompt: &'static str,
    pub title: &'static str,
    pub detail: &'static str,
    pub model: &'static str,
    pub local: bool,
    pub full_mode: bool,
    pub voice_preview: bool,
}

pub const CORE_STATES: &[SampleState] = &[
    SampleState {
        slug: "idle",
        state: PreviewState::Idle,
        prompt: "",
        title: "",
        detail: "",
        model: "Gemini",
        local: false,
        full_mode: false,
        voice_preview: false,
    },
    SampleState {
        slug: "planning",
        state: PreviewState::Planning,
        prompt: "Open Notepad and draft today's standup notes",
        title: "Planning",
        detail: "Reading the active window and choosing the next step…",
        model: "Gemini",
        local: false,
        full_mode: false,
        voice_preview: false,
    },
    SampleState {
        slug: "acting",
        state: PreviewState::Acting,
        prompt: "Reply to Sarah's message in Slack",
        title: "Acting",
        detail: "Step 2 of 3 · Clicking the message field in Slack",
        model: "Ollama · qwen",
        local: true,
        full_mode: false,
        voice_preview: false,
    },
    SampleState {
        slug: "confirmation",
        state: PreviewState::Confirmation,
        prompt: "Send invoice email to billing@example.com",
        title: "Needs confirmation",
        detail: "Ask mode · Review target window before sending email",
        model: "Gemini",
        local: false,
        full_mode: false,
        voice_preview: false,
    },
    SampleState {
        slug: "paused",
        state: PreviewState::Paused,
        prompt: "Type summary into Word",
        title: "Paused",
        detail: "Paused on your mouse or keyboard input. Resume or stop.",
        model: "Gemini",
        local: false,
        full_mode: false,
        voice_preview: false,
    },
    SampleState {
        slug: "done",
        state: PreviewState::Done,
        prompt: "Scroll down in Firefox",
        title: "Done",
        detail: "Completed in 42 ms · 0 model calls (instant command)",
        model: "Ollama · qwen",
        local: true,
        full_mode: false,
        voice_preview: false,
    },
    SampleState {
        slug: "failed",
        state: PreviewState::Failed,
        prompt: "Click Export report",
        title: "Couldn't complete",
        detail: "Export button wasn't found. Bring the window forward and retry.",
        model: "Gemini",
        local: false,
        full_mode: false,
        voice_preview: false,
    },
    SampleState {
        slug: "full_acting",
        state: PreviewState::Acting,
        prompt: "Install helper update via winget",
        title: "Acting in Full mode",
        detail: "No confirmation prompts · Press Ctrl+Alt+S or double-Esc to stop",
        model: "Gemini",
        local: false,
        full_mode: true,
        voice_preview: false,
    },
];

pub const VOICE_PREVIEW_STATES: &[SampleState] = &[
    SampleState {
        slug: "voice_idle",
        state: PreviewState::VoiceIdle,
        prompt: "",
        title: "Voice preview · Ready",
        detail: "Phase 7 preview only — microphone is inactive",
        model: "Gemini",
        local: false,
        full_mode: false,
        voice_preview: true,
    },
    SampleState {
        slug: "voice_listening",
        state: PreviewState::VoiceListening,
        prompt: "Open Chrome and check…",
        title: "Voice preview · Listening",
        detail: "Phase 7 preview only — no audio is recorded",
        model: "Gemini",
        local: false,
        full_mode: false,
        voice_preview: true,
    },
    SampleState {
        slug: "voice_transcribing",
        state: PreviewState::VoiceTranscribing,
        prompt: "",
        title: "Voice preview · Transcribing",
        detail: "Phase 7 preview only — converting sample speech to text",
        model: "Gemini",
        local: false,
        full_mode: false,
        voice_preview: true,
    },
    SampleState {
        slug: "voice_muted",
        state: PreviewState::VoiceMuted,
        prompt: "",
        title: "Voice preview · Muted",
        detail: "Phase 7 preview only — microphone muted",
        model: "Gemini",
        local: false,
        full_mode: false,
        voice_preview: true,
    },
    SampleState {
        slug: "voice_error",
        state: PreviewState::VoiceError,
        prompt: "",
        title: "Voice preview · Mic unavailable",
        detail: "Phase 7 preview only — check Windows microphone permissions",
        model: "Gemini",
        local: false,
        full_mode: false,
        voice_preview: true,
    },
];

pub fn render_design_png(
    design: BarDesign,
    sample: &SampleState,
    dark: bool,
    scale_factor: f32,
    out_path: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let window = ensure_window();

    let logical_w = 664u32;
    let logical_h = if sample.state == PreviewState::Idle {
        84u32
    } else {
        140u32
    };
    let phys_w = (logical_w as f32 * scale_factor).round() as u32;
    let phys_h = (logical_h as f32 * scale_factor).round() as u32;

    window.set_size(slint::PhysicalSize::new(phys_w, phys_h));
    window.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor });

    let ui = CommandBarPreview::new()?;
    ui.set_design(design);
    ui.set_preview_state(sample.state);
    ui.set_dark_mode(dark);
    ui.set_full_mode(sample.full_mode);
    ui.set_model_is_local(sample.local);
    ui.set_model_label(sample.model.into());
    ui.set_prompt_text(sample.prompt.into());
    ui.set_status_title(sample.title.into());
    ui.set_status_detail(sample.detail.into());
    ui.set_show_voice_preview(sample.voice_preview);
    ui.show()?;

    let bg = if dark {
        PremultipliedRgbaColor {
            red: 0x14,
            green: 0x14,
            blue: 0x14,
            alpha: 0xff,
        }
    } else {
        PremultipliedRgbaColor {
            red: 0xe9,
            green: 0xec,
            blue: 0xf0,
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
    fn render_three_command_bar_designs_and_voice_previews() {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("docs")
            .join("screenshots")
            .join("designs");

        let designs = [
            ("design_a", BarDesign::FloatingPill),
            ("design_b", BarDesign::SplitCard),
            ("design_c", BarDesign::CompactIsland),
        ];

        for (dir_name, design) in designs {
            let dir = base.join(dir_name);
            for dark in [false, true] {
                let theme = if dark { "dark" } else { "light" };
                for sample in CORE_STATES {
                    let p100 = dir.join(format!("{}_{theme}_100.png", sample.slug));
                    render_design_png(design, sample, dark, 1.0, &p100).expect("render 100%");
                    assert!(p100.exists());
                }
                for slug in ["idle", "acting", "full_acting"] {
                    let sample = CORE_STATES.iter().find(|s| s.slug == slug).unwrap();
                    let p150 = dir.join(format!("{slug}_{theme}_150.png"));
                    render_design_png(design, sample, dark, 1.5, &p150).expect("render 150%");
                    assert!(p150.exists());
                }
            }
        }

        // Voice state previews (Phase 7 icons only) rendered on Design A in light & dark
        let voice_dir = base.join("voice_preview");
        for dark in [false, true] {
            let theme = if dark { "dark" } else { "light" };
            for sample in VOICE_PREVIEW_STATES {
                let p = voice_dir.join(format!("{}_{theme}_100.png", sample.slug));
                render_design_png(BarDesign::FloatingPill, sample, dark, 1.0, &p)
                    .expect("render voice preview");
                assert!(p.exists());
            }
        }
    }
}
