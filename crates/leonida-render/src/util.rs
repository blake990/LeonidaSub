//! Shared overlay window geometry, cleanup, and HUD content hashing helpers.

use crate::police::PoliceView;
use leonida_core::config::{ChannelDisplayMode, HdrWhiteLevelMode, LeonidaConfig};
use leonida_core::snapshot::HudSnapshot;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, EnumWindows, GetClassNameW, GetClientRect, GetSystemMetrics,
    GetWindowThreadProcessId, PostMessageW, ShowWindowAsync, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE,
    WM_CLOSE,
};

pub(crate) const OVERLAY_CLASS_STR: &str = "LeonidaSubDCompOverlay";

/// Inset overlay height by 2 px so the game window is strictly larger than the overlay,
/// preventing ViceHook's window finder from picking the overlay window.
#[inline]
pub(crate) fn inset_overlay_rect(rect: RECT) -> RECT {
    let h = (rect.bottom - rect.top - 2).max(1);
    RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.top + h,
    }
}

pub(crate) fn resolve_target_rect(target_hwnd: usize) -> Option<RECT> {
    if target_hwnd != 0 {
        let target = HWND(target_hwnd as *mut _);
        let mut client = RECT::default();
        if unsafe { GetClientRect(target, &mut client) }.is_ok() {
            let mut tl = POINT {
                x: client.left,
                y: client.top,
            };
            let mut br = POINT {
                x: client.right,
                y: client.bottom,
            };
            if unsafe {
                ClientToScreen(target, &mut tl).as_bool()
                    && ClientToScreen(target, &mut br).as_bool()
            } && br.x > tl.x
                && br.y > tl.y
            {
                return Some(RECT {
                    left: tl.x,
                    top: tl.y,
                    right: br.x,
                    bottom: br.y,
                });
            }
        }
        return None;
    }
    let w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1);
    let h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(1);
    Some(RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    })
}

pub(crate) fn is_overlay_window(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    let mut class = [0u16; 64];
    unsafe {
        if GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0 || pid != GetCurrentProcessId() {
            return false;
        }
        let len = GetClassNameW(hwnd, &mut class) as usize;
        String::from_utf16_lossy(&class[..len]) == OVERLAY_CLASS_STR
    }
}

pub(crate) fn cleanup_orphaned_dcomp_windows(keep_hwnd: HWND) {
    struct Ctx {
        pid: u32,
        keep: isize,
    }
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &*(lparam.0 as *const Ctx);
        if hwnd.0 as isize == ctx.keep {
            return BOOL(1);
        }
        let mut pid: u32 = 0;
        let tid = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != ctx.pid {
            return BOOL(1);
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut class) as usize;
        if String::from_utf16_lossy(&class[..len]) == OVERLAY_CLASS_STR {
            let _ = ShowWindowAsync(hwnd, SW_HIDE);
            if tid == GetCurrentThreadId() {
                let _ = DestroyWindow(hwnd);
            } else {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        BOOL(1)
    }

    let ctx = Ctx {
        pid: unsafe { GetCurrentProcessId() },
        keep: keep_hwnd.0 as isize,
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&ctx as *const Ctx as isize));
    }
}

/// Hide the overlay window asynchronously without touching Z-order.
pub fn emergency_hide_overlay_hwnd(raw_hwnd: usize) {
    if raw_hwnd == 0 {
        return;
    }
    let hwnd = HWND(raw_hwnd as *mut _);
    if is_overlay_window(hwnd) {
        unsafe {
            let _ = ShowWindowAsync(hwnd, SW_HIDE);
        }
    }
}

/// Fast content hash covering ONLY main-HUD fields (radio, police, probe, settings,
/// native subtitle size), excluding `revision`, lyric motion, and `overhead_captions`.
pub(crate) fn compute_hud_content_hash(snap: &HudSnapshot, cfg: &LeonidaConfig) -> Option<u64> {
    let opacity = cfg.render.opacity.clamp(0.0, 1.0);
    let mut h = DefaultHasher::new();
    snap.settings.hash(&mut h);
    snap.history.hash(&mut h);
    if snap.history.is_some() {
        cfg.history.background_opacity.to_bits().hash(&mut h);
        cfg.render.ui_scale.clamp(0.5, 2.5).to_bits().hash(&mut h);
        std::mem::discriminant(&cfg.render.hdr_white_level).hash(&mut h);
        if let HdrWhiteLevelMode::FixedNits(nits) = cfg.render.hdr_white_level {
            nits.to_bits().hash(&mut h);
        }
    }
    if !snap.visible || opacity <= 0.01 {
        return (snap.settings.is_some() || snap.history.is_some()).then(|| h.finish());
    }
    let police = PoliceView::from_hud(snap, cfg);
    let radio = &snap.radio_caption;
    let show_radio = radio.visible
        && cfg.radio.display != ChannelDisplayMode::Off
        && radio.alpha * opacity > 0.01
        && !radio.source.trim().is_empty();
    let probe = snap.probe_status.as_deref().filter(|s| !s.is_empty());
    if !show_radio
        && !police.visible()
        && probe.is_none()
        && snap.settings.is_none()
        && snap.history.is_none()
    {
        return None;
    }
    cfg.render.outline.hash(&mut h);
    opacity.to_bits().hash(&mut h);
    cfg.render.ui_scale.clamp(0.5, 2.5).to_bits().hash(&mut h);
    std::mem::discriminant(&cfg.render.hdr_white_level).hash(&mut h);
    if let HdrWhiteLevelMode::FixedNits(nits) = cfg.render.hdr_white_level {
        nits.to_bits().hash(&mut h);
    }
    show_radio.hash(&mut h);
    if show_radio {
        (cfg.radio.display as u8).hash(&mut h);
        cfg.radio.bottom_margin_px.to_bits().hash(&mut h);
        radio.alpha.to_bits().hash(&mut h);
        radio.station_name.hash(&mut h);
        radio.speaker.hash(&mut h);
        radio.source.hash(&mut h);
    }
    if show_radio || police.layers().2 {
        cfg.radio.max_width_px.to_bits().hash(&mut h);
        snap.native_subtitle_size
            .scale_factor()
            .to_bits()
            .hash(&mut h);
    }
    if police.layers().2 {
        cfg.police.caption_bottom_margin_px.to_bits().hash(&mut h);
    }
    if police.visible() {
        police.hash(&mut h);
    }
    probe.hash(&mut h);
    Some(h.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use leonida_core::{DeploymentItem, PoliceHudState, PoliceSuspectCard, PoliceVisualState};

    fn wanted() -> HudSnapshot {
        HudSnapshot {
            visible: true,
            police: PoliceHudState {
                visible: true,
                wanted_level: 2,
                card_alpha: 1.0,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn settings_stay_editable_while_subtitles_are_invisible() {
        use leonida_core::panel::Settings;
        let mut snap = HudSnapshot::default();
        let mut cfg = LeonidaConfig::default();
        cfg.render.opacity = 0.0;
        let mut panel = Settings::default();
        snap.settings = Some(panel.view(&cfg));
        let initial = compute_hud_content_hash(&snap, &cfg).unwrap();
        panel.input(
            leonida_core::controls::Chord { vk: 0x45, mods: 0 },
            &mut cfg,
        );
        panel.open = true;
        panel.input(
            leonida_core::controls::Chord { vk: 0x45, mods: 0 },
            &mut cfg,
        );
        snap.settings = Some(panel.view(&cfg));
        let switched = compute_hud_content_hash(&snap, &cfg).unwrap();
        assert_ne!(initial, switched);
        snap.settings = None;
        assert_eq!(compute_hud_content_hash(&snap, &cfg), None);
    }

    #[test]
    fn invalid_game_window_never_falls_back_to_the_primary_monitor() {
        assert!(resolve_target_rect(usize::MAX).is_none());
        let rect = inset_overlay_rect(RECT {
            left: -1920,
            top: 50,
            right: 0,
            bottom: 1130,
        });
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (-1920, 50, 0, 1128)
        );
    }

    #[test]
    fn static_police_hud_reacts_to_config_and_hidden_layers_stay_idle() {
        let mut snap = wanted();
        let mut cfg = LeonidaConfig::default();
        cfg.police.show_status_card = true;
        let hash = compute_hud_content_hash;
        assert_eq!(hash(&snap, &cfg), None);
        snap.police.location_text = Some("Pier".into());
        let card = hash(&snap, &cfg).unwrap();
        snap.police.wanted_level = 6;
        assert_eq!(hash(&snap, &cfg), Some(card));
        cfg.police.display = ChannelDisplayMode::Off;
        assert_eq!(hash(&snap, &cfg), None);
        cfg.police.display = ChannelDisplayMode::On;
        assert_eq!(hash(&snap, &cfg), Some(card));
        cfg.police.anchor = leonida_core::config::OverlayAnchor::TopRight;
        assert_ne!(hash(&snap, &cfg), Some(card));
        cfg.police.show_status_card = false;
        assert_eq!(hash(&snap, &cfg), None);
        snap.police.caption_visible = true;
        snap.police.caption_alpha = 1.0;
        snap.police.caption_source = "Dispatch".into();
        let caption = hash(&snap, &cfg).unwrap();
        snap.police.location_text = Some("Downtown".into());
        assert_eq!(hash(&snap, &cfg), Some(caption));
        cfg.render.ui_scale = 1.5;
        assert_ne!(hash(&snap, &cfg), Some(caption));
        cfg.render.opacity = 0.0;
        assert_eq!(hash(&snap, &cfg), None);
    }

    #[test]
    fn tactical_changes_invalidate_the_hud_without_a_new_caption() {
        let mut snap = wanted();
        let mut cfg = LeonidaConfig::default();
        cfg.police.show_status_card = true;
        cfg.police.show_major_event_banner = true;
        let hash = |s: &HudSnapshot| compute_hud_content_hash(s, &cfg);
        let mut previous = hash(&snap);
        let mut changed = |s: &HudSnapshot| {
            let next = hash(s);
            assert_ne!(previous, next);
            previous = next;
        };
        snap.police.location_text = Some("Vice Beach".into());
        changed(&snap);
        snap.police.mobility_text = Some("On foot".into());
        changed(&snap);
        snap.police.tracker_text = Some("Signal lost".into());
        changed(&snap);
        snap.police.threat_tags.push("High speed".into());
        changed(&snap);
        snap.police.suspects_count_label = Some("2 suspects".into());
        changed(&snap);
        snap.police.suspects.push(PoliceSuspectCard::default());
        snap.police.suspects[0].clothing.top_color_hex = Some(0x123456);
        changed(&snap);
        snap.police.suspects[0].clothing.headgear = Some("Cap".into());
        changed(&snap);
        snap.police.suspects[0].clothing.full_body = Some("Jumpsuit".into());
        changed(&snap);
        snap.police.deployments.push(DeploymentItem {
            unit_label: "Patrol".into(),
            age_sec: 7.1,
            ..Default::default()
        });
        changed(&snap);
        snap.police.deployments[0].stage_label = "On scene".into();
        changed(&snap);
        snap.police.deployments[0].age_sec = 8.1;
        changed(&snap);
        snap.police.major_event.visible = true;
        snap.police.major_event.alpha = 1.0;
        snap.police.major_event.title = "Backup".into();
        changed(&snap);
        snap.police.major_event.detail = "Arrived".into();
        changed(&snap);
        snap.police.card_alpha = 0.0;
        changed(&snap);
    }

    #[test]
    fn historical_reports_only_redraw_on_visible_age_or_alert_changes() {
        let mut snap = wanted();
        let mut cfg = LeonidaConfig::default();
        cfg.police.show_status_card = true;
        let hash = |s: &HudSnapshot| compute_hud_content_hash(s, &cfg);
        snap.police.deployments.push(DeploymentItem {
            unit_label: "Patrol".into(),
            age_sec: 20.0,
            remaining_sec: 0.02,
            ..Default::default()
        });
        let fresh = hash(&snap);
        snap.police.deployments[0].remaining_sec = 0.0;
        assert_ne!(fresh, hash(&snap));
        snap.police.deployments[0].age_sec = 60.3;
        snap.police.mobility_text = Some("On foot".into());
        snap.police.mobility_age_sec = 64.3;
        snap.police.tracker_text = Some("Signal lost".into());
        snap.police.tracker_age_sec = 69.0;
        let minute = hash(&snap);
        snap.police.deployments[0].age_sec = 101.0;
        snap.police.mobility_age_sec = 105.0;
        snap.police.tracker_age_sec = 110.0;
        assert_eq!(minute, hash(&snap));
        snap.police.tracker_age_sec = 120.0;
        assert_ne!(minute, hash(&snap));
    }

    #[test]
    fn only_visible_time_changes_trigger_redraws() {
        let mut snap = wanted();
        let mut cfg = LeonidaConfig::default();
        cfg.police.show_status_card = true;
        let hash = |s: &HudSnapshot| compute_hud_content_hash(s, &cfg);
        let idle = hash(&snap);
        snap.revision += 1;
        snap.lyrics.position_sec = 5.0;
        snap.police.visual_age_sec = 2.0;
        assert_eq!(idle, hash(&snap));
        snap.police.visual_state = PoliceVisualState::VisualConfirmed;
        let confirmed = hash(&snap);
        assert_ne!(idle, confirmed);
        snap.police.visual_age_sec = 2.8;
        assert_eq!(confirmed, hash(&snap));
        snap.police.visual_age_sec = 3.0;
        assert_ne!(confirmed, hash(&snap));
        snap.police.visual_age_sec = 61.0;
        let minute = hash(&snap);
        snap.police.visual_age_sec = 73.0;
        assert_eq!(minute, hash(&snap));
        snap.police.deployments.push(DeploymentItem {
            age_sec: 14.1,
            ..Default::default()
        });
        let age_hash = hash(&snap);
        snap.police.deployments[0].age_sec = 14.2;
        assert_eq!(age_hash, hash(&snap));
        snap.police.deployments[0].age_sec = 15.2;
        assert_ne!(age_hash, hash(&snap));
    }
}
