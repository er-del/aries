"""Generate original Fluent-style 24x24 single-color SVG icons for Aries (MIT OR Apache-2.0).

All icons are hand-authored geometric vector paths owned by the Aries project,
sized on a 24x24 grid with consistent 1.75px strokes and round caps/joins so
they tint cleanly via Slint's `colorize` property in both light and dark themes.
"""
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "assets" / "ui" / "icons"
OUT.mkdir(parents=True, exist_ok=True)

HEAD = (
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" '
    'width="24" height="24" fill="none" stroke="#1b1b1b" '
    'stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">'
)
TAIL = "</svg>\n"

ICONS: dict[str, tuple[str, str]] = {
    # Command bar & execution states
    "search": (
        '<circle cx="11" cy="11" r="7"/><path d="M20 20l-4.2-4.2"/>',
        "Search input & memory filter",
    ),
    "send": (
        '<path d="M4 12h16"/><path d="M14 6l6 6-6 6"/>',
        "Submit command prompt",
    ),
    "dismiss": (
        '<path d="M6 6l12 12"/><path d="M18 6L6 18"/>',
        "Close command bar or dialog",
    ),
    "sparkle": (
        '<path d="M12 3l1.9 5.6L19.5 10.5l-5.6 1.9L12 18l-1.9-5.6L4.5 10.5l5.6-1.9L12 3z"/>'
        '<path d="M19 16l.8 2.2L22 19l-2.2.8L19 22l-.8-2.2L16 19l2.2-.8L19 16z"/>',
        "Planning / AI thinking state",
    ),
    "play": (
        '<path d="M7 5.5v13l11-6.5-11-6.5z" fill="#1b1b1b" stroke="none"/>',
        "Acting / Resume button",
    ),
    "pause": (
        '<rect x="6.5" y="5" width="3.8" height="14" rx="1.2" fill="#1b1b1b" stroke="none"/>'
        '<rect x="13.7" y="5" width="3.8" height="14" rx="1.2" fill="#1b1b1b" stroke="none"/>',
        "Paused state indicator",
    ),
    "stop": (
        '<rect x="6" y="6" width="12" height="12" rx="2.5" fill="#1b1b1b" stroke="none"/>',
        "Stop button / Stopped state",
    ),
    "check-circle": (
        '<circle cx="12" cy="12" r="9"/><path d="M8.5 12.2l2.4 2.4 4.6-5"/>',
        "Done / verified state",
    ),
    "alert-circle": (
        '<circle cx="12" cy="12" r="9"/><path d="M12 8v4.5"/><circle cx="12" cy="16" r="0.6" fill="#1b1b1b"/>',
        "Failed / error state",
    ),
    "shield-alert": (
        '<path d="M12 3l7.5 3v5.5c0 4.6-3.1 8.4-7.5 9.5-4.4-1.1-7.5-4.9-7.5-9.5V6L12 3z"/>'
        '<path d="M12 8.5v4"/><circle cx="12" cy="15.8" r="0.6" fill="#1b1b1b"/>',
        "Confirmation prompt & Full permission mode indicator",
    ),
    "shield-check": (
        '<path d="M12 3l7.5 3v5.5c0 4.6-3.1 8.4-7.5 9.5-4.4-1.1-7.5-4.9-7.5-9.5V6L12 3z"/>'
        '<path d="M9 12.2l2 2 4-4.2"/>',
        "Ask mode / protected status",
    ),
    "cloud": (
        '<path d="M7.5 18h9.5a4 4 0 00.8-7.9A5.5 5.5 0 007.2 8.8 3.5 3.5 0 007.5 18z"/>',
        "Hosted cloud model indicator",
    ),
    "laptop": (
        '<rect x="4.5" y="5.5" width="15" height="10" rx="1.8"/>'
        '<path d="M2.5 18.5h19"/>',
        "Local on-device model indicator",
    ),
    # Voice preview icons (Phase 7 only; unused in live app until Phase 7)
    "mic": (
        '<rect x="9" y="3.5" width="6" height="10.5" rx="3"/>'
        '<path d="M5.5 11.5a6.5 6.5 0 0013 0"/><path d="M12 18v2.5"/><path d="M9 20.5h6"/>',
        "Voice preview: idle microphone (Phase 7)",
    ),
    "mic-listening": (
        '<path d="M4 12v0"/><path d="M4 10v4"/><path d="M8 7v10"/><path d="M12 4.5v15"/>'
        '<path d="M16 7.5v9"/><path d="M20 10v4"/>',
        "Voice preview: listening waveform (Phase 7)",
    ),
    "mic-transcribing": (
        '<circle cx="6.5" cy="12" r="1.6" fill="#1b1b1b" stroke="none"/>'
        '<circle cx="12" cy="12" r="1.6" fill="#1b1b1b" stroke="none"/>'
        '<circle cx="17.5" cy="12" r="1.6" fill="#1b1b1b" stroke="none"/>',
        "Voice preview: transcribing speech (Phase 7)",
    ),
    "mic-muted": (
        '<rect x="9" y="3.5" width="6" height="10.5" rx="3"/>'
        '<path d="M5.5 11.5a6.5 6.5 0 0011 4.6"/><path d="M12 18v2.5"/><path d="M9 20.5h6"/>'
        '<path d="M4 4l16 16"/>',
        "Voice preview: muted microphone (Phase 7)",
    ),
    "mic-error": (
        '<rect x="9" y="3.5" width="6" height="10.5" rx="3"/>'
        '<path d="M5.5 11.5a6.5 6.5 0 009.5 5.8"/><path d="M12 18v2.5"/>'
        '<path d="M19 14.5v3.5"/><circle cx="19" cy="20.4" r="0.6" fill="#1b1b1b"/>',
        "Voice preview: microphone error (Phase 7)",
    ),
    # Remaining Phase 5 screens (Home, Models, Memory, Activity, Settings)
    "home": (
        '<path d="M4 10.5L12 4l8 6.5V19a1.5 1.5 0 01-1.5 1.5h-4.2v-5.5H9.7v5.5H5.5A1.5 1.5 0 014 19v-8.5z"/>',
        "Main window: Home navigation",
    ),
    "cpu": (
        '<rect x="7" y="7" width="10" height="10" rx="1.8"/>'
        '<path d="M10 3v4M14 3v4M10 17v4M14 17v4M3 10h4M3 14h4M17 10h4M17 14h4"/>',
        "Main window: Models navigation",
    ),
    "database": (
        '<ellipse cx="12" cy="6.5" rx="7" ry="3"/>'
        '<path d="M5 6.5v11c0 1.66 3.13 3 7 3s7-1.34 7-3v-11"/>'
        '<path d="M5 12c0 1.66 3.13 3 7 3s7-1.34 7-3"/>',
        "Main window: Memory navigation",
    ),
    "activity": (
        '<path d="M3 12h4l2.5-6 4.5 12 2.5-6H21"/>',
        "Main window: Activity log navigation",
    ),
    "settings": (
        '<circle cx="12" cy="12" r="3"/>'
        '<path d="M19.4 15a1.6 1.6 0 00.3 1.8l.1.1a2 2 0 11-2.8 2.8l-.1-.1a1.6 1.6 0 00-1.8-.3 '
        '1.6 1.6 0 00-1 1.5V21a2 2 0 11-4 0v-.1a1.6 1.6 0 00-1-1.5 1.6 1.6 0 00-1.8.3l-.1.1a2 2 0 '
        '11-2.8-2.8l.1-.1a1.6 1.6 0 00.3-1.8 1.6 1.6 0 00-1.5-1H3a2 2 0 110-4h.1a1.6 1.6 0 '
        '001.5-1 1.6 1.6 0 00-.3-1.8l-.1-.1a2 2 0 112.8-2.8l.1.1a1.6 1.6 0 001.8.3 1.6 1.6 0 '
        '001-1.5V3a2 2 0 114 0v.1a1.6 1.6 0 001 1.5 1.6 1.6 0 001.8-.3l.1-.1a2 2 0 112.8 2.8l-.1.1a1.6 '
        '1.6 0 00-.3 1.8 1.6 1.6 0 001.5 1H21a2 2 0 110 4h-.1a1.6 1.6 0 00-1.5 1z"/>',
        "Main window: Settings navigation",
    ),
    "key": (
        '<circle cx="8.5" cy="14.5" r="4"/>'
        '<path d="M11.5 11.5L20 3"/><path d="M16 7l2.5 2.5"/>',
        "Models: API key stored in Credential Manager",
    ),
    "lock": (
        '<rect x="5" y="11" width="14" height="9" rx="2"/>'
        '<path d="M8.5 11V8a3.5 3.5 0 017 0v3"/>',
        "Password field / protected input notice",
    ),
    "trash": (
        '<path d="M4.5 7h15"/><path d="M9 7V4.8h6V7"/>'
        '<path d="M7 7l1 12.5a1.5 1.5 0 001.5 1.4h5a1.5 1.5 0 001.5-1.4L17 7"/>',
        "Memory: delete entry",
    ),
    "edit": (
        '<path d="M4 20h4.2L19 9.2a2 2 0 00-2.8-2.8L5.4 17.2 4 20z"/>',
        "Memory: edit entry",
    ),
    "download": (
        '<path d="M12 4v11"/><path d="M7.5 11l4.5 4.5 4.5-4.5"/>'
        '<path d="M4.5 19.5h15"/>',
        "Memory: export saved entries",
    ),
    "sun": (
        '<circle cx="12" cy="12" r="4"/>'
        '<path d="M12 3v2M12 19v2M3 12h2M19 12h2M5.6 5.6l1.4 1.4M17 17l1.4 1.4M18.4 5.6L17 7M7 17l-1.4 1.4"/>',
        "Settings: light theme",
    ),
    "moon": (
        '<path d="M20 14.5A8 8 0 019.5 4a6.5 6.5 0 1010.5 10.5z"/>',
        "Settings: dark theme",
    ),
    "info": (
        '<circle cx="12" cy="12" r="9"/><path d="M12 11v5"/><circle cx="12" cy="8" r="0.6" fill="#1b1b1b"/>',
        "Information / data-use notice",
    ),
    "refresh": (
        '<path d="M20 11a8 8 0 10-2 5.3"/><path d="M20 6v5h-5"/>',
        "Refresh / retry / test connection",
    ),
    "chevron-right": (
        '<path d="M9 6l6 6-6 6"/>',
        "Disclosure / step indicator",
    ),
}


def main():
    rows = []
    for name, (body, use) in sorted(ICONS.items()):
        path = OUT / f"{name}.svg"
        path.write_text(f"{HEAD}{body}{TAIL}", encoding="utf-8")
        rows.append(f"| `icons/{name}.svg` | Original Aries vector asset | MIT OR Apache-2.0 | {use} |")

    manifest = (
        "# Aries UI Assets\n\n"
        "All SVG icons under `assets/ui/icons/` are original 24×24 single-color geometric vectors\n"
        "authored for Aries (inspired by Windows 11 Fluent stroke conventions), generated by\n"
        "`scripts/generate_ui_icons.py` and safe to redistribute under **MIT OR Apache-2.0**.\n\n"
        "Voice icons (`mic*.svg`) are stored for **previews and Phase 7** only — no audio capture\n"
        "or visible microphone button is wired into the live app until Phase 7.\n\n"
        "| Path | Source | Licence | Intended use |\n"
        "|---|---|---|---|\n"
        + "\n".join(rows)
        + "\n"
    )
    (ROOT / "assets" / "ui" / "ASSETS.md").write_text(manifest, encoding="utf-8")
    print(f"Wrote {len(ICONS)} SVG icons to {OUT} and manifest to assets/ui/ASSETS.md")


if __name__ == "__main__":
    main()
