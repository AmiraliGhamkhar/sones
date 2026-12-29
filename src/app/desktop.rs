//! The interactive Windows desktop application.
//!
//! Wires the real pieces together: WASAPI capture (`cpal`), the local
//! TinyASR models, the medical text pipeline, guarded Win32 injection and
//! the native no-activate overlay with a global start/stop hotkey. The
//! UI thread runs the Win32 message loop; all audio, ASR, processing and
//! injection work runs on the [`ApplicationService`] worker thread.

use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, TranslateMessage,
};

use crate::app::composition::{ApplicationService, build_windows_core};
use crate::config::Config;
use crate::error::Error;
use crate::ui::floating::{UiMailbox, UiSnapshot};
use crate::ui::hotkey::Hotkey;
use crate::ui::overlay::Overlay;

/// Bounded UI → core action queue size.
const ACTION_QUEUE: usize = 32;

/// Run the desktop application until the user quits or Windows asks the
/// process to end. Returns after the worker finalized and joined.
pub fn run(mut config: Config) -> Result<(), Error> {
    // Before any window exists: crisp, correctly sized UI on 125 % / 150 %
    // displays instead of a bitmap-stretched (blurry) button.
    let awareness = crate::ui::dpi::enable_per_monitor_awareness();
    tracing::info!(?awareness, "DPI awareness");
    // Started from Explorer or a shortcut, the working directory is not
    // necessarily the install folder: find relative model paths next to
    // the executable when they are not under the working directory.
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
    {
        for path in [
            &mut config.asr.model,
            &mut config.asr.vad,
            &mut config.asr.para,
        ] {
            *path = crate::config::resolve_beside(path, &exe_dir);
        }
    }
    let hotkey =
        Hotkey::parse(&config.ui.hotkey).map_err(|e| Error::Platform(format!("ui.hotkey: {e}")))?;
    let show_overlay = config.ui.overlay;
    let initial = UiSnapshot {
        overlay_position: (
            config.ui.position_x.unwrap_or(24),
            config.ui.position_y.unwrap_or(24),
        ),
        high_contrast: config.ui.high_contrast,
        caret_preview: config.ui.caret_preview,
        ..UiSnapshot::default()
    };

    let core = build_windows_core(config)?;
    let (mailbox, actions) = UiMailbox::new(ACTION_QUEUE);
    let service = ApplicationService::spawn(core, mailbox.clone(), actions)?;

    let mut overlay = Overlay::create(mailbox, initial, true).map_err(Error::Platform)?;
    if let Err(err) = overlay.register_hotkey(&hotkey) {
        // Another program owns this combination. The overlay buttons still
        // work; the user can pick another `ui.hotkey`.
        tracing::warn!(error = %err, hotkey = %config_hotkey_name(&hotkey), "global hotkey unavailable");
    }
    if show_overlay {
        overlay.show();
    }
    tracing::info!("desktop app ready");

    let mut msg = MSG::default();
    loop {
        // SAFETY: `msg` is a live local MSG the call fills; no other pointers.
        let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if got.0 <= 0 {
            break;
        }
        // SAFETY: `msg` is the MSG just filled by GetMessageW/PeekMessageW on this thread.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if overlay.quit_requested() {
            break;
        }
    }

    overlay.hide();
    // Joins the worker after it stopped, finalized and delivered (or
    // parked for recovery) any active episode.
    service.shutdown();
    drop(overlay);
    tracing::info!("desktop app stopped");
    Ok(())
}

fn config_hotkey_name(hotkey: &Hotkey) -> String {
    let mut parts = Vec::new();
    if hotkey.ctrl {
        parts.push("Ctrl".to_string());
    }
    if hotkey.alt {
        parts.push("Alt".to_string());
    }
    if hotkey.shift {
        parts.push("Shift".to_string());
    }
    if hotkey.win {
        parts.push("Win".to_string());
    }
    parts.push(format!("VK 0x{:02X}", hotkey.vk));
    parts.join("+")
}
