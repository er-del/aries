use std::io::{self, BufRead, IsTerminal, Write};

use aries::{
    control::{
        CommandOutcome, ControlError, ControlHandle, FailureDetail, SessionEvent, SessionState,
    },
    host::{Host, IpcHost},
    i18n::{I18nCatalog, Locale, MsgKey::*},
    overlay::{
        OverlayEvent, ReviewActivation,
        bridge::{
            BridgeCommand, BridgeEvent, BridgeOverlay, emit_event, emit_task_done_once,
            is_pipe_broken, parse_command_line,
        },
    },
    ui_copy::HINT_DOUBLE_ESC,
};
use tokio::sync::mpsc;

use super::Error;

// A pending Tokio stdin read can keep runtime shutdown waiting for Enter
// after Stop or double-Escape. The console reader owns no session resources.
fn console() -> io::Result<mpsc::Receiver<io::Result<String>>> {
    let (tx, rx) = mpsc::channel(8);
    std::thread::Builder::new()
        .name("aries-stdin".into())
        .spawn(move || {
            for line in io::stdin().lock().lines() {
                let failed = line.is_err();
                if tx.blocking_send(line).is_err() || failed {
                    break;
                }
            }
        })?;
    Ok(rx)
}

fn show(
    state: SessionState,
    cause: Option<aries::control::PauseCause>,
    error_pause: bool,
    locale: Locale,
) {
    let key = match state {
        SessionState::Ready => StatusReady,
        SessionState::Listening => StatusListening,
        SessionState::Running => StatusRunning,
        SessionState::Paused => cause.map_or(
            if error_pause {
                StatusPausedError
            } else {
                StatusPausedShort
            },
            |cause| cause.message_key(),
        ),
        SessionState::Editing => StatusEditing,
        SessionState::Reviewing => StatusReviewing,
        SessionState::Terminated => StatusStopped,
    };
    eprintln!("{}", I18nCatalog::new(locale).text(key));
}

pub async fn run_with_bridge(
    control: &ControlHandle,
    prompt: Option<String>,
    locale: Locale,
    bridge: Option<&BridgeOverlay>,
) -> Result<(), Error> {
    let mut events = control.events().await?;
    let interactive = io::stdin().is_terminal();
    let mut lines = console()?;
    let initial = control.status().await?;
    let mut eof = false;
    let mut writing = false;
    let mut failed = false;
    let mut pending = false;
    let has_initial_prompt = prompt.is_some();
    let initial_prompt_text = prompt.clone();
    let mut prompt_started = false;
    let mut manually_paused = false;
    let mut mic_muted = false;
    let mut task_done_emitted = false;
    let mut reply_buf = String::new();
    if bridge.is_some() {
        aries::control::physical_gate::set_waiting_notifier(Some(std::sync::Arc::new(
            |waiting| {
                if waiting {
                    emit_event(&BridgeEvent::Status {
                        state: "waiting".into(),
                        message: "Waiting for you".into(),
                    });
                } else {
                    emit_event(&BridgeEvent::Status {
                        state: "acting".into(),
                        message: "Continuing…".into(),
                    });
                }
            },
        )));
    } else {
        aries::control::physical_gate::set_waiting_notifier(Some(std::sync::Arc::new(
            |waiting| {
                if waiting {
                    eprintln!("Waiting for you");
                }
            },
        )));
    }
    eprintln!("Type a command, /resume or quit. {HINT_DOUBLE_ESC}.");
    show(
        initial.state,
        initial.pause_cause,
        initial.error_pause,
        locale,
    );
    if initial.state == SessionState::Terminated {
        if bridge.is_some() {
            emit_task_done_once(&mut task_done_emitted, false, "Stopped before starting.".into());
        }
        return Ok(());
    }
    if let Some(text) = prompt {
        if bridge.is_some() {
            emit_event(&BridgeEvent::Status {
                state: "planning".into(),
                message: "Thinking…".into(),
            });
        }
        control.command(text).await?;
        prompt_started = true;
        pending = matches!(
            control.status().await?.state,
            SessionState::Running | SessionState::Reviewing
        );
    }
    // Drain a command already accepted from stdin or --prompt. Continuous
    // voice input alone must never keep a closed terminal session running.
    while !eof || pending || manually_paused {
        tokio::select! {
            biased;
            event = events.recv() => match event? {
                SessionEvent::State(state) => {
                    if writing {
                        println!();
                        writing = false;
                    }
                    if bridge.is_some() && !reply_buf.is_empty() && matches!(
                        state,
                        SessionState::Ready | SessionState::Paused | SessionState::Terminated
                    ) {
                        emit_event(&BridgeEvent::Reply {
                            text: reply_buf.trim().to_string(),
                            is_final: true,
                        });
                        reply_buf.clear();
                    }
                    if state == SessionState::Paused {
                        let status = control.status().await?;
                        if status.state == state {
                            show(state, status.pause_cause, status.error_pause, locale);
                            if bridge.is_some() {
                                if mic_muted {
                                    emit_event(&BridgeEvent::Status {
                                        state: "muted".into(),
                                        message: "Mic off".into(),
                                    });
                                } else {
                                    emit_event(&BridgeEvent::Status {
                                        state: "paused".into(),
                                        message: "Paused".into(),
                                    });
                                }
                            }
                        }
                    } else {
                        show(state, None, false, locale);
                        if bridge.is_some() {
                            let (s, m) = match state {
                                SessionState::Running => ("acting", "Working on task…"),
                                SessionState::Reviewing => ("confirm", "Waiting for your confirmation"),
                                SessionState::Ready => ("done", "Completed"),
                                SessionState::Listening => ("listening", "Listening"),
                                SessionState::Terminated => ("stopped", "Stopped"),
                                _ => ("planning", "Working…"),
                            };
                            emit_event(&BridgeEvent::Status {
                                state: s.into(),
                                message: m.into(),
                            });
                        }
                    }
                    if state == SessionState::Terminated {
                        if bridge.is_some() {
                            emit_task_done_once(
                                &mut task_done_emitted,
                                false,
                                "Cancelled immediately. Held keys released.".into(),
                            );
                        }
                        break;
                    }
                    if state == SessionState::Ready
                        && bridge.is_some()
                        && has_initial_prompt
                        && prompt_started
                        && !manually_paused
                    {
                        emit_task_done_once(
                            &mut task_done_emitted,
                            !failed,
                            if failed {
                                "Task ended with an error.".into()
                            } else {
                                "Done.".into()
                            },
                        );
                        break;
                    }
                    if bridge.is_some() && is_pipe_broken() {
                        break;
                    }
                    if !matches!(state, SessionState::Running | SessionState::Reviewing) {
                        pending = false;
                    }
                }
                SessionEvent::Text(delta) => {
                    if bridge.is_none() {
                        let mut stdout = io::stdout().lock();
                        stdout.write_all(delta.as_bytes())?;
                        stdout.flush()?;
                        writing = true;
                    } else {
                        reply_buf.push_str(&delta);
                        let trimmed = reply_buf.trim().to_string();
                        if !trimmed.is_empty() {
                            emit_event(&BridgeEvent::Reply {
                                text: trimmed,
                                is_final: false,
                            });
                        }
                    }
                }
                SessionEvent::Error(reason) if !interactive => {
                    if let Ok(status) = control.status().await
                        && status.state == SessionState::Paused {
                        show(status.state, status.pause_cause, status.error_pause, locale);
                    }
                    if bridge.is_some() {
                        emit_task_done_once(&mut task_done_emitted, false, reason.clone());
                        return Ok(());
                    }
                    return Err(reason.into());
                }
                SessionEvent::Error(reason) => {
                    eprintln!("{reason}");
                    failed = true;
                }
            },
            line = lines.recv(), if !eof => {
                let Some(line) = line else {
                    eof = true;
                    continue;
                };
                let line = line?;
                let text = line.trim();
                if text.is_empty() {
                    continue;
                }
                if let Some(b) = bridge
                    && let Some(cmd) = parse_command_line(text)
                {
                    match cmd {
                        BridgeCommand::ConfirmResponse {
                            review_id,
                            presentation_id,
                            allow,
                            verified_physical,
                        } => {
                            if allow && verified_physical {
                                b.push_event(OverlayEvent::ConfirmClicked(ReviewActivation {
                                    review_id,
                                    presentation_id,
                                    verified_origin: true,
                                }));
                            } else {
                                b.push_event(OverlayEvent::CancelClicked(presentation_id));
                            }
                        }
                        BridgeCommand::Stop => {
                            manually_paused = false;
                            mic_muted = false;
                            b.push_event(OverlayEvent::StopClicked);
                        }
                        BridgeCommand::Pause => {
                            manually_paused = true;
                            let _ = control.pause().await;
                            emit_event(&BridgeEvent::Status {
                                state: "paused".into(),
                                message: "Paused".into(),
                            });
                        }
                        BridgeCommand::Resume => {
                            let was_manual_pause = manually_paused;
                            let _ = control.resume().await;
                            manually_paused = false;
                            mic_muted = false;
                            if was_manual_pause
                                && let Some(orig) = initial_prompt_text.as_deref()
                            {
                                emit_event(&BridgeEvent::Status {
                                    state: "acting".into(),
                                    message: "Continuing…".into(),
                                });
                                let cont = format!("Continue the paused task: {orig}");
                                if control.command(cont).await.is_ok() {
                                    pending = true;
                                }
                            } else {
                                emit_event(&BridgeEvent::Status {
                                    state: "ready".into(),
                                    message: "Ready".into(),
                                });
                            }
                        }
                        BridgeCommand::InterruptSettings {
                            mouse_pauses,
                            keyboard_pauses,
                        } => {
                            aries::control::physical_gate::set_pause_settings(
                                mouse_pauses,
                                keyboard_pauses,
                            );
                            let _ = control
                                .set_interrupt_prefs(mouse_pauses, keyboard_pauses)
                                .await;
                        }
                        BridgeCommand::SetMicEnabled { enabled } => {
                            // Keep the single long-lived runner alive: toggle pause/listening only.
                            if enabled {
                                mic_muted = false;
                                let _ = control.resume().await;
                                manually_paused = false;
                                emit_event(&BridgeEvent::Status {
                                    state: "listening".into(),
                                    message: "Listening".into(),
                                });
                            } else {
                                mic_muted = true;
                                manually_paused = true;
                                let _ = control.pause().await;
                                emit_event(&BridgeEvent::Status {
                                    state: "muted".into(),
                                    message: "Mic off".into(),
                                });
                            }
                        }
                        BridgeCommand::BargeInPause { reason } => {
                            // Pause current action and forward the correction cue to the same session.
                            manually_paused = true;
                            let _ = control.pause().await;
                            emit_event(&BridgeEvent::Status {
                                state: "listening".into(),
                                message: if reason.trim().is_empty() {
                                    "Listening for correction…".into()
                                } else {
                                    reason
                                },
                            });
                        }
                        BridgeCommand::SetExecutionMode { mode, full_mode } => {
                            // Mode semantics:
                            // - "guide" (Guided): drawing tools / on-screen markers only; no clicks/types/open/close.
                            // - "dry-run" / "preview" / "background" (Preview): Standard + Ask (~80-90% safe actions without asking).
                            // - "drive" / "autopilot" (Autopilot): Standard + Full (~95% without asking; critical blocks still enforced).
                            let exec_mode = match mode.as_str() {
                                "guide" | "guided" => aries::control::ExecutionMode::Guide,
                                _ => aries::control::ExecutionMode::Standard,
                            };
                            let _ = control.set_execution_mode(exec_mode).await;
                            if full_mode && exec_mode == aries::control::ExecutionMode::Standard {
                                if let Ok(token) =
                                    aries::control::permission::authorize_full_mode_from_ui(
                                        true, true,
                                    )
                                {
                                    let _ = control.set_permission_mode_full(token).await;
                                }
                            } else {
                                let _ = aries::control::permission::store_ask_mode();
                                let _ = control.set_permission_mode_ask().await;
                            }
                        }
                        BridgeCommand::Quit => {
                            if !reply_buf.trim().is_empty() {
                                emit_event(&BridgeEvent::Reply {
                                    text: reply_buf.trim().to_string(),
                                    is_final: true,
                                });
                                reply_buf.clear();
                            }
                            emit_task_done_once(&mut task_done_emitted, !failed, "Stopped.".into());
                            break;
                        }
                    }
                    continue;
                }
                if text.eq_ignore_ascii_case("quit") || matches!(text, "/quit" | "/stop") {
                    // The operator has already seen any recoverable error.
                    if interactive {
                        failed = false;
                    }
                    break;
                }
                let reconnect = text == "/reconnect";
                let resume = text == "/resume";
                let result = if reconnect {
                    control.reconnect_monitor().await
                } else if resume {
                    control.resume().await
                } else {
                    control.command(line).await
                };
                match result {
                    Ok(()) => {
                        if reconnect {
                            eprintln!("Physical input monitor reconnected. Press or move on desktop, then run /resume.");
                        } else {
                            if !resume {
                                pending = matches!(control.status().await?.state, SessionState::Running | SessionState::Reviewing);
                            }
                            failed = false;
                        }
                    }
                    Err(ControlError::Blocked(_)) if interactive => {
                        failed = true;
                        eprintln!("Use /reconnect if the monitor disconnected, /resume after a pause, or finish the current review.");
                    }
                    Err(ControlError::Model(aries::models::ModelError::Unavailable(reason))) if interactive => {
                        failed = true;
                        eprintln!("{reason}");
                    }
                    Err(ControlError::Desktop(e)) if interactive => {
                        failed = true;
                        eprintln!("{e}. Use /reconnect after restoring physical input.");
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        }
    }
    if writing {
        println!();
    }
    if failed {
        return Err("The command did not finish.".into());
    }
    Ok(())
}

async fn show_attached(host: &IpcHost) -> Result<(), Error> {
    let status = host.daemon_status().await?;
    show(
        status.session.state,
        status.session.pause_cause,
        status.session.error_pause,
        status.settings.locale,
    );
    Ok(())
}

fn failure_message(detail: FailureDetail) -> String {
    let mut message = format!("Command failed ({:?}, {:?})", detail.stage, detail.kind);
    if let Some(code) = detail.http_status {
        message.push_str(&format!(" HTTP {code}"));
    }
    if let Some(code) = detail.rpc_code {
        message.push_str(&format!(" RPC {code}"));
    }
    if let Some(code) = detail.os_error {
        message.push_str(&format!(" OS error {code}"));
    }
    message
}

/// IPC v2 returns a terminal acknowledgement per prompt. Closing the console
/// detaches without stopping the resident session.
pub async fn attached(host: &IpcHost, prompt: Option<String>) -> Result<(), Error> {
    let mut lines = console()?;
    let mut first = prompt;
    show_attached(host).await?;
    loop {
        let line = match first.take() {
            Some(prompt) => prompt,
            None => match lines.recv().await {
                Some(line) => line?,
                None => return Ok(()),
            },
        };
        match line.trim() {
            "" => continue,
            "/quit" => return Ok(()),
            text if text.eq_ignore_ascii_case("quit") => return Ok(()),
            "/stop" => return Ok(host.stop().await?),
            "/pause" => host.pause().await?,
            "/resume" => host.resume().await?,
            "/reconnect" => return Err("Reconnect the monitor at the resident desktop".into()),
            _ => {
                let (outcome, failure) = host.prompt(line).await?;
                // A later status failure must never overwrite a confirmed outcome.
                let status = show_attached(host).await;
                match outcome {
                    Some(CommandOutcome::Failed) => {
                        let Some(detail) = failure else {
                            return Err("Command failed".into());
                        };
                        return Err(failure_message(detail).into());
                    }
                    Some(CommandOutcome::Cancelled | CommandOutcome::Stopped) => {
                        return Err("Command cancelled".into());
                    }
                    Some(CommandOutcome::Planned) => eprintln!("Planned"),
                    Some(CommandOutcome::AppliedUnverified) => {
                        if let Some(detail) = failure {
                            return Err(format!(
                                "Applied without verification. {}",
                                failure_message(detail)
                            )
                            .into());
                        }
                        eprintln!("Applied without verification")
                    }
                    Some(CommandOutcome::Completed) | None => {}
                }
                status?;
                continue;
            }
        }
        show_attached(host).await?;
    }
}
