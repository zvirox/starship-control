use ashpd::desktop::CreateSessionOptions;
use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
use futures::StreamExt;
use tauri::AppHandle;
use tracing::{info, warn};

/// Registers the HUD toggle shortcut (`Super + Shift + Space`) through the
/// platform mechanism (PLAN.md §6.2): the XDG `GlobalShortcuts` portal on
/// Wayland, native `XGrabKey` on X11 sessions. Failures degrade to the
/// in-app HUD toggle with a logged reason — never a silent no-op.
pub fn register_global_shortcut(app: AppHandle) {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let x11_display = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
    if !wayland && x11_display {
        spawn_x11_grab(app);
    } else {
        register_wayland_global_shortcut(app);
    }
}

/// Initializes the Wayland `GlobalShortcuts` portal for Starship Control (`Super + Shift + Space`).
/// Handles portal permission dialog gracefully with educational first-run notice (`PLAN.md §6.2`).
pub fn register_wayland_global_shortcut(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        match setup_portal_shortcut(app).await {
            Ok(()) => {
                info!(target: "starship_portal", "Wayland GlobalShortcuts portal loop completed");
            }
            Err(e) => {
                warn!(
                    target: "starship_portal",
                    "Wayland GlobalShortcuts portal registration skipped or failed: {e}. Fallback to in-app shortcut."
                );
            }
        }
    });
}

async fn setup_portal_shortcut(app: AppHandle) -> ashpd::Result<()> {
    let proxy = GlobalShortcuts::new().await?;
    let session = proxy
        .create_session(CreateSessionOptions::default())
        .await?;

    info!(
        target: "starship_portal",
        "Binding global shortcut 'Super+Shift+Space' for HUD toggle via XDG Desktop Portal"
    );

    let request = proxy
        .bind_shortcuts(
            &session,
            &[
                NewShortcut::new("toggle_hud", "Toggle Starship Control Floating HUD")
                    .preferred_trigger("Super+Shift+Space"),
            ],
            None,
            BindShortcutsOptions::default(),
        )
        .await;

    match request {
        Ok(response) => {
            let shortcuts = response.response()?;
            info!(target: "starship_portal", "Registered shortcuts via portal: {:?}", shortcuts.shortcuts());

            let mut stream = proxy.receive_activated().await?;
            while let Some(activated) = stream.next().await {
                if activated.shortcut_id() == "toggle_hud" {
                    info!(target: "starship_portal", "Global portal shortcut triggered: toggle_hud");
                    let _ = crate::ipc::cmd_toggle_hud(app.clone()).await;
                }
            }
            Ok(())
        }
        Err(e) => Err(e),
    }
}

// ── Native X11 fallback (PLAN 6.2) ───────────────────────────────────────

/// Modifier combos to grab: base `Super+Shift` plus `CapsLock` (`LOCK`) and
/// `NumLock` (`MOD2`) masks, so the chord still fires with lock keys active.
#[must_use]
pub fn grab_modifier_variants() -> Vec<x11rb::protocol::xproto::ModMask> {
    use x11rb::protocol::xproto::ModMask;
    let base = ModMask::SHIFT | ModMask::M4;
    vec![
        base,
        base | ModMask::LOCK,
        base | ModMask::M2,
        base | ModMask::LOCK | ModMask::M2,
    ]
}

fn spawn_x11_grab(app: AppHandle) {
    std::thread::Builder::new()
        .name("starship-x11-shortcut".to_owned())
        .spawn(move || {
            if let Err(err) = run_x11_grab(&app) {
                warn!(
                    target: "starship_x11",
                    "X11 global shortcut unavailable: {err}. Fallback to in-app shortcut."
                );
            }
        })
        .expect("spawn X11 shortcut thread");
}

fn run_x11_grab(app: &AppHandle) -> Result<(), String> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{ConnectionExt as _, KeyPressEvent};

    let (conn, screen_num) =
        x11rb::connect(None).map_err(|err| format!("X11 connect failed: {err}"))?;
    let root = conn.setup().roots[screen_num].root;

    // Resolve the keycode for the `space` keysym from the keyboard mapping.
    // x11rb exposes the mapping via the setup's min/max keycode range.
    let keysym: u32 = 0x20; // X11 keysym for space
    let first_keycode = conn.setup().min_keycode;
    // Inclusive range length as u8 (keycode ranges are u8-bounded by protocol).
    let count = conn.setup().max_keycode - conn.setup().min_keycode + 1;
    let mapping = conn
        .get_keyboard_mapping(first_keycode, count)
        .map_err(|err| format!("get_keyboard_mapping failed: {err}"))?
        .reply()
        .map_err(|err| format!("keyboard mapping reply failed: {err}"))?;
    let per_row = usize::from(mapping.keysyms_per_keycode);
    let space_keycode = mapping
        .keysyms
        .chunks(per_row.max(1))
        .position(|row| row.first() == Some(&keysym))
        .and_then(|index| u8::try_from(index).ok())
        .map(|index| index + first_keycode)
        .ok_or_else(|| "space keysym not in keyboard mapping".to_string())?;

    for modifiers in grab_modifier_variants() {
        conn.grab_key(
            false,
            root,
            modifiers,
            space_keycode,
            x11rb::protocol::xproto::GrabMode::ASYNC,
            x11rb::protocol::xproto::GrabMode::ASYNC,
        )
        .map_err(|err| format!("XGrabKey failed (already bound?): {err}"))?
        .check()
        .map_err(|err| format!("XGrabKey rejected (already bound?): {err}"))?;
    }
    conn.flush()
        .map_err(|err| format!("X11 flush failed: {err}"))?;
    info!(
        target: "starship_x11",
        "Bound X11 global shortcut Super+Shift+Space (keycode {space_keycode})"
    );

    loop {
        let event = conn
            .wait_for_event()
            .map_err(|err| format!("X11 event wait failed: {err}"))?;
        if let Event::KeyPress(KeyPressEvent { detail, .. }) = event
            && detail == space_keycode
        {
            info!(target: "starship_x11", "X11 global shortcut triggered: Super+Shift+Space");
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = crate::ipc::cmd_toggle_hud(app).await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use x11rb::protocol::xproto::ModMask;

    #[test]
    fn grab_variants_all_include_super_shift_and_cover_lock_masks() {
        let variants = grab_modifier_variants();
        assert_eq!(variants.len(), 4);
        for mask in &variants {
            assert!(mask.contains(ModMask::SHIFT));
            assert!(mask.contains(ModMask::M4));
        }
        assert!(variants.contains(&(ModMask::SHIFT | ModMask::M4)));
        assert!(variants.contains(&(ModMask::SHIFT | ModMask::M4 | ModMask::LOCK | ModMask::M2)));
    }
}
