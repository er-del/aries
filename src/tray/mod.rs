//! Native hosts publish availability changes even while no menu is open.
use futures::stream::BoxStream;
use tokio::sync::watch;

use crate::{
    config::HudStyle,
    overlay::panel::{PanelAction, QuickPanel},
};

mod win32;

pub fn platform_tray() -> std::sync::Arc<dyn TrayHost> {
    win32::start()
}

/// Returns `true` when the Aries desktop UI process already holds its single-instance mutex.
pub fn desktop_ui_running() -> bool {
    win32::desktop_ui_running()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrayAvailability {
    Available,
    #[default]
    Unavailable,
}

impl TrayAvailability {
    /// Fall back to the last visible HUD style when `TrayOnly` has no active tray icon.
    pub fn resolved_style(self, style: HudStyle, last_visible: HudStyle) -> HudStyle {
        if style == HudStyle::TrayOnly && self == Self::Unavailable {
            if last_visible == HudStyle::TrayOnly {
                HudStyle::Pill
            } else {
                last_visible
            }
        } else {
            style
        }
    }

    pub fn is_hud_visible(self, style: HudStyle, last_visible: HudStyle) -> bool {
        self.resolved_style(style, last_visible) != HudStyle::TrayOnly
    }
}

pub trait TrayHost: Send + Sync {
    fn availability(&self) -> watch::Receiver<TrayAvailability>;
    fn actions(&self) -> BoxStream<'static, PanelAction>;
    fn update(&self, panel: QuickPanel) -> std::io::Result<()>;
    /// Explicitly remove the tray icon and join the tray thread before process exit.
    fn shutdown(&self) {}
}

/// Headless hosts keep the fallback companion available for their entire lifetime.
#[derive(Default)]
pub struct NoopTrayHost;

impl TrayHost for NoopTrayHost {
    fn availability(&self) -> watch::Receiver<TrayAvailability> {
        watch::channel(TrayAvailability::Unavailable).1
    }
    fn actions(&self) -> BoxStream<'static, PanelAction> {
        Box::pin(futures::stream::pending())
    }
    fn update(&self, _: QuickPanel) -> std::io::Result<()> {
        Ok(())
    }
}
