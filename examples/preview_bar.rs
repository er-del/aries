//! Standalone preview launcher for the 3 Slint command bar designs.
//! Uses sample data only — never touches the control core, permissions, or desktop.
//!
//! Usage:
//!   cargo run --example preview_bar -- a           # Design A (Floating Pill)
//!   cargo run --example preview_bar -- b --dark    # Design B (Split Card, dark)
//!   cargo run --example preview_bar -- c --state acting --full

use aries::ui::{
    BarDesign, CommandBarPreview,
    design_preview::{CORE_STATES, VOICE_PREVIEW_STATES},
};
use slint::ComponentHandle;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    let design_arg = args
        .first()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "a".into());
    let design = match design_arg.as_str() {
        "a" | "1" | "pill" | "floating-pill" => BarDesign::FloatingPill,
        "b" | "2" | "card" | "split-card" => BarDesign::SplitCard,
        "c" | "3" | "island" | "compact-island" => BarDesign::CompactIsland,
        other => {
            eprintln!("Unknown design '{other}'. Choose a (Floating Pill), b (Split Card), or c (Compact Island).");
            std::process::exit(2);
        }
    };

    let dark = args.iter().any(|a| a == "--dark");
    let full_override = args.iter().any(|a| a == "--full");
    let state_slug = args
        .windows(2)
        .find(|w| w[0] == "--state")
        .map(|w| w[1].as_str())
        .unwrap_or("acting");

    let sample = CORE_STATES
        .iter()
        .chain(VOICE_PREVIEW_STATES.iter())
        .find(|s| s.slug == state_slug)
        .unwrap_or(&CORE_STATES[2]);

    let ui = CommandBarPreview::new()?;
    ui.set_design(design);
    ui.set_dark_mode(dark);
    ui.set_preview_state(sample.state);
    ui.set_full_mode(sample.full_mode || full_override);
    ui.set_model_is_local(sample.local);
    ui.set_model_label(sample.model.into());
    ui.set_prompt_text(sample.prompt.into());
    ui.set_status_title(sample.title.into());
    ui.set_status_detail(sample.detail.into());
    ui.set_show_voice_preview(sample.voice_preview);

    println!(
        "Previewing design={design_arg} state={} dark={dark} full={}",
        sample.slug,
        sample.full_mode || full_override
    );
    println!("This preview uses sample data only and controls nothing.");
    ui.run()?;
    Ok(())
}
