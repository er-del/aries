//! Preview launcher for Phase 5 Steps 3 & 4: Main Window, Setup Wizard, Confirmation Prompt, and Tray.
//!
//! Usage:
//!   cargo run --example preview_app -- main
//!   cargo run --example preview_app -- setup
//!   cargo run --example preview_app -- confirm
//!   cargo run --example preview_app -- confirm --password-refused
//!   cargo run --example preview_app -- tray
//!   cargo run --example preview_app -- tray --full

use std::{path::PathBuf, time::Duration};

use aries::{
    control::permission::{ActionSource, RiskCategory},
    overlay::{
        hud_snapshot::set_full_mode_indicator,
        panel::QuickPanel,
    },
    tray::platform_tray,
    ui::{
        ConfirmPromptWindow, MainTab, MainWindow,
        confirm::{ConfirmationController, ConfirmationOutcome, TargetFingerprint},
        main_vm::{load_action_log_file, load_providers_from_toml},
    },
};
use futures::StreamExt;
use slint::{ComponentHandle, ModelRc, Timer, TimerMode, VecModel};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "main".into());
    let dark = args.iter().any(|a| a == "--dark");
    let full = args.iter().any(|a| a == "--full");
    let pw_refused = args.iter().any(|a| a == "--password-refused");

    set_full_mode_indicator(full);

    match mode.as_str() {
        "main" => run_main(dark, full),
        "setup" => run_setup(dark),
        "confirm" => run_confirm(dark, pw_refused),
        "tray" => run_tray(full),
        other => {
            eprintln!("Unknown preview '{other}'. Choose: main | setup | confirm | tray");
            std::process::exit(2);
        }
    }
}

fn run_main(dark: bool, full: bool) -> Result<(), Box<dyn std::error::Error>> {
    // REAL data: config/models.toml providers
    let toml_text = std::fs::read_to_string("config/models.toml")
        .unwrap_or_else(|_| include_str!("../config/models.toml").to_string());
    let providers = load_providers_from_toml(&toml_text, "gemini");

    // REAL data: newest action_log-*.jsonl under %LOCALAPPDATA%\Aries if present
    let data_dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Aries");
    let mut log_file = None;
    if let Ok(entries) = std::fs::read_dir(&data_dir) {
        let mut logs: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("action_log-") && n.ends_with(".jsonl"))
            })
            .collect();
        logs.sort();
        log_file = logs.pop();
    }
    let (activity, skipped) = log_file
        .as_deref()
        .map(|p| load_action_log_file(p, 50))
        .unwrap_or_default();

    println!("Main Window preview:");
    println!("  REAL data: {} providers from config/models.toml", providers.len());
    println!(
        "  REAL data: {} activity rows ({} skipped) from {:?}",
        activity.len(),
        skipped,
        log_file
    );
    println!("  Not connected: Memory CRUD, Credential Manager key entry, live daemon actions.");

    let ui = MainWindow::new()?;
    ui.set_dark_mode(dark);
    ui.set_full_mode_active(full);
    ui.set_active_tab(MainTab::Home);
    ui.set_data_dir(data_dir.display().to_string().into());
    ui.set_skipped_log_lines(skipped as i32);
    ui.set_providers(ModelRc::new(VecModel::from(providers)));
    ui.set_activity_rows(ModelRc::new(VecModel::from(activity)));
    ui.set_memory_rows(ModelRc::new(VecModel::from(Vec::new())));

    let ui_weak = ui.as_weak();
    ui.on_toggle_theme(move || {
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_dark_mode(!ui.get_dark_mode());
        }
    });
    let ui_weak = ui.as_weak();
    ui.on_switch_to_ask(move || {
        set_full_mode_indicator(false);
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_full_mode_active(false);
        }
    });

    ui.run()?;
    Ok(())
}

fn run_setup(dark: bool) -> Result<(), Box<dyn std::error::Error>> {
    use aries::{
        config::credman::CredManStore,
        desktop::FakeDesktop,
        ui::{
            SetupWizardWindow,
            keys_vm::{KeyOpResult, save_provider_key},
            setup::{
                SetupWizardController, detect_local_endpoints, run_dry_run_on_fake,
                screenshot_decline_notice,
            },
        },
    };

    let local = detect_local_endpoints();
    let local_text = if local.is_empty() {
        "No Ollama (11434) or LM Studio (1234) detected right now.".to_string()
    } else {
        let names: Vec<String> = local
            .iter()
            .map(|(n, a)| format!("{n} at {a}"))
            .collect();
        format!("Detected: {}", names.join(", "))
    };
    println!("First-run Setup Wizard preview:");
    println!("  Local detection: {local_text}");
    println!("  Keys save to real Windows Credential Manager (never printed or logged).");
    println!("  Dry run uses FakeDesktop and guarantees 0 inputs sent.");

    let ctrl = std::rc::Rc::new(std::cell::RefCell::new(SetupWizardController::default()));
    let ui = SetupWizardWindow::new()?;
    ui.set_dark_mode(dark);
    ui.set_local_detected(local_text.into());

    let ui_weak = ui.as_weak();
    let ctrl_p = ctrl.clone();
    ui.on_pick_provider(move |id, is_local| {
        ctrl_p.borrow_mut().pick_provider(id.as_str(), is_local);
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_selected_provider(
                if id == "gemini" {
                    "Google Gemini"
                } else {
                    "Local (Ollama / LM Studio)"
                }
                .into(),
            );
            ui.set_step_index(if is_local { 3 } else { 2 });
        }
    });

    let ui_weak = ui.as_weak();
    ui.on_save_key(move |raw| {
        let store = CredManStore::default();
        let msg = match save_provider_key(&store, "gemini", "GEMINI_API_KEY", raw.as_str()) {
            KeyOpResult::Saved { masked, .. } => format!("Saved: {masked}"),
            KeyOpResult::Rejected(r) => r.to_string(),
            KeyOpResult::Failed(e) => e,
            KeyOpResult::Removed { .. } => "Removed".into(),
        };
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_key_status(msg.into());
        }
    });

    let ui_weak = ui.as_weak();
    ui.on_test_connection(move || {
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_test_result(
                "Offline preview: live provider ping connects in Step 5 daemon wiring.".into(),
            );
        }
    });

    let ui_weak = ui.as_weak();
    ui.on_run_dry_run(move || {
        let desktop = FakeDesktop::new();
        let plan = run_dry_run_on_fake(&desktop, "Open Notepad and draft a note");
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_dry_run_action(plan.intended_action.into());
            ui.set_dry_run_target(plan.target_summary.into());
        }
    });

    let ui_weak = ui.as_weak();
    let ctrl_c = ctrl.clone();
    ui.on_set_screenshot_consent(move |allow| {
        ctrl_c.borrow_mut().set_screenshot_consent(allow);
        if let Some(ui) = ui_weak.upgrade() {
            if allow {
                ui.set_consent_notice("Allowed screenshots for the selected hosted provider.".into());
            } else {
                ui.set_consent_notice(screenshot_decline_notice().into());
            }
            ui.set_step_index(6);
        }
    });

    let ui_weak = ui.as_weak();
    let ctrl_s = ctrl.clone();
    ui.on_skip_setup(move || {
        ctrl_s.borrow_mut().skip();
        println!("Setup skipped — can resume from the same step later.");
        if let Some(ui) = ui_weak.upgrade() {
            let _ = ui.hide();
        }
    });

    let ui_weak = ui.as_weak();
    let ctrl_f = ctrl.clone();
    ui.on_finish_setup(move || {
        ctrl_f.borrow_mut().finish();
        println!("Setup finished.");
        if let Some(ui) = ui_weak.upgrade() {
            let _ = ui.hide();
        }
    });

    ui.run()?;
    Ok(())
}

fn run_confirm(dark: bool, pw_refused: bool) -> Result<(), Box<dyn std::error::Error>> {
    println!("Confirmation Prompt preview (SAMPLE action — controls nothing):");
    println!("  Focus starts on Deny. Esc denies. Timeout auto-denies in 30 s.");
    println!(
        "  Password-refused mode: {pw_refused}. Not connected to live ControlRuntime."
    );

    let target = TargetFingerprint {
        app: "Outlook.exe".into(),
        window_title: if pw_refused {
            "Sign in to account".into()
        } else {
            "Compose — Invoice #1042".into()
        },
        window_id: 42,
    };
    let ctrl = std::rc::Rc::new(std::cell::RefCell::new(ConfirmationController::new(
        if pw_refused {
            "Type into password field"
        } else {
            "Click Send button in Outlook"
        },
        target,
        if pw_refused {
            RiskCategory::Credentials
        } else {
            RiskCategory::Sending
        },
        ActionSource::Model,
        pw_refused,
        pw_refused,
    )));

    let ui = ConfirmPromptWindow::new()?;
    ui.set_dark_mode(dark);
    {
        let c = ctrl.borrow();
        ui.set_action_summary(c.action_summary.as_str().into());
        ui.set_target_app(c.target.app.as_str().into());
        ui.set_target_window(c.target.window_title.as_str().into());
        ui.set_category_label(format!("{:?}", c.category).into());
        ui.set_requested_by(c.source_label().into());
        ui.set_has_sensitive_text(c.has_sensitive_text);
        ui.set_password_refused(c.password_refused);
        ui.set_remaining_seconds(c.remaining_seconds as i32);
    }
    ui.invoke_focus_deny();

    let timer = Timer::default();
    let ui_weak = ui.as_weak();
    let ctrl_t = ctrl.clone();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        let mut c = ctrl_t.borrow_mut();
        if c.tick_second() == ConfirmationOutcome::TimedOut {
            println!("Outcome: TimedOut (denied automatically)");
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_remaining_seconds(0);
                ui.set_decision_notice("Timed out and denied automatically.".into());
            }
        } else if let Some(ui) = ui_weak.upgrade() {
            ui.set_remaining_seconds(c.remaining_seconds as i32);
        }
    });

    let ui_weak = ui.as_weak();
    let ctrl_d = ctrl.clone();
    ui.on_deny_clicked(move || {
        ctrl_d.borrow_mut().deny_via_escape();
        println!("Outcome: Denied");
        if let Some(ui) = ui_weak.upgrade() {
            let _ = ui.hide();
        }
    });

    let ui_weak = ui.as_weak();
    ui.on_allow_once_clicked(move || {
        println!("Preview Allow once clicked (real app verifies physical input via WH_KEYBOARD_LL/WH_MOUSE_LL).");
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_decision_notice("Preview only — real approval requires physical input check.".into());
        }
    });

    ui.run()?;
    Ok(())
}

fn run_tray(full: bool) -> Result<(), Box<dyn std::error::Error>> {
    println!("Real Win32 Aries Tray preview (right-click the Aries icon in the system tray).");
    println!("  full_mode_active = {full} (no 'Switch to Full' menu item).");
    println!("  Not connected to live daemon — menu clicks print to stdout; Quit exits.");
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async move {
        let tray = platform_tray();
        let panel = QuickPanel {
            active_route: Some("Gemini · gemini-3.5-flash-lite".into()),
            ..Default::default()
        };
        let _ = tray.update(panel);
        let mut actions = tray.actions();
        while let Some(action) = actions.next().await {
            println!("Tray action: {action:?}");
            if matches!(action, aries::overlay::PanelAction::SwitchToAsk) {
                set_full_mode_indicator(false);
                let _ = tray.update(QuickPanel::default());
            }
            if matches!(action, aries::overlay::PanelAction::Quit) {
                break;
            }
        }
    });
    Ok(())
}
