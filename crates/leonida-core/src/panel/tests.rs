use super::*;

fn press(panel: &mut Settings, cfg: &mut LeonidaConfig, vk: u32) -> Event {
    panel.input(Chord { vk, mods: 0 }, cfg)
}

#[test]
fn channel_switches_remain_independent_and_use_new_keys() {
    let mut panel = Settings::default();
    let mut cfg = LeonidaConfig::default();
    cfg.npc.display = Mode::Off;
    cfg.radio.display = Mode::On;
    press(&mut panel, &mut cfg, 0xdc); // '\'
    let view = panel.view(&cfg);
    assert_eq!(view.rows.len(), 11);
    assert_eq!(view.rows[1].value, "On"); // Car Radio
    assert_eq!(view.rows[4].value, "Off"); // Pedestrians
                                           // Dependent pedestrian rows should appear disabled when Pedestrians is off.
    assert!(!view.rows[5].enabled);
    assert!(!view.rows[6].enabled);
    assert!(!view.rows[7].enabled);

    // Down arrow to Police Dispatch (index 3), Spacebar toggles off.
    for _ in 0..3 {
        press(&mut panel, &mut cfg, 0x28);
    }
    assert_eq!(press(&mut panel, &mut cfg, 0x20), Event::Changed);
    assert_eq!(cfg.police.display, Mode::Off);
    assert_eq!(cfg.radio.display, Mode::On);

    // E moves to next tab (Appearance), Q wraps back to Subtitles.
    assert_eq!(press(&mut panel, &mut cfg, 0x45), Event::None);
    assert_eq!(panel.page, 1);
    assert_eq!(press(&mut panel, &mut cfg, 0x51), Event::None);
    assert_eq!(panel.page, 0);

    // Esc closes the menu.
    press(&mut panel, &mut cfg, 0x1b);
    assert!(!panel.open);
    assert_eq!(press(&mut panel, &mut cfg, 0x23), Event::Preview);
}

#[test]
fn controller_buttons_navigate_adjust_switch_hints_and_close() {
    let mut panel = Settings::default();
    let mut cfg = LeonidaConfig::default();
    press(&mut panel, &mut cfg, 0xdc);
    assert!(!panel.view(&cfg).using_controller);

    // R1 moves to Appearance tab and switches footer hints to PlayStation glyphs.
    panel.controller_input(ControllerButton::R1, &mut cfg);
    let view = panel.view(&cfg);
    assert_eq!(panel.page, 1);
    assert!(view.using_controller);
    assert_eq!(view.hints[0].0, "L1/R1");

    // L1 moves back to Subtitles tab.
    panel.controller_input(ControllerButton::L1, &mut cfg);
    assert_eq!(panel.page, 0);

    // D-Pad Down to Pedestrian Style (index 5): Cross cycles forward, Square cycles backward.
    for _ in 0..5 {
        panel.controller_input(ControllerButton::DpadDown, &mut cfg);
    }
    assert_eq!(cfg.npc.style, NpcCaptionStyle::OffsetCallout);
    assert_eq!(
        panel.controller_input(ControllerButton::Cross, &mut cfg),
        Event::Changed
    );
    assert_eq!(cfg.npc.style, NpcCaptionStyle::Mist);
    assert_eq!(
        panel.controller_input(ControllerButton::Square, &mut cfg),
        Event::Changed
    );
    assert_eq!(cfg.npc.style, NpcCaptionStyle::OffsetCallout);

    // D-Pad Down to Blocked Visibility (index 7): D-Pad Left/Right steps by 5% from 75%.
    panel.controller_input(ControllerButton::DpadDown, &mut cfg);
    panel.controller_input(ControllerButton::DpadDown, &mut cfg);
    assert!((cfg.npc.blocked_opacity - 0.75).abs() < 1e-5);
    panel.controller_input(ControllerButton::DpadRight, &mut cfg);
    assert!((cfg.npc.blocked_opacity - 0.80).abs() < 1e-5);
    panel.controller_input(ControllerButton::DpadLeft, &mut cfg);
    panel.controller_input(ControllerButton::DpadLeft, &mut cfg);
    assert!((cfg.npc.blocked_opacity - 0.70).abs() < 1e-5);

    // Keyboard input switches footer hints back to keyboard.
    press(&mut panel, &mut cfg, 0x26);
    assert!(!panel.view(&cfg).using_controller);

    // Circle closes the menu.
    panel.controller_input(ControllerButton::Circle, &mut cfg);
    assert!(!panel.open);
}

#[test]
fn reset_requires_double_press_confirmation() {
    let mut panel = Settings::default();
    let mut cfg = LeonidaConfig::default();
    cfg.npc.blocked_opacity = 0.25;
    press(&mut panel, &mut cfg, 0xdc);
    // First R press asks for confirmation without changing settings.
    assert_eq!(press(&mut panel, &mut cfg, 0x52), Event::None);
    assert!(panel.confirm_reset);
    assert!((cfg.npc.blocked_opacity - 0.25).abs() < 1e-5);
    // Moving cancels confirmation.
    press(&mut panel, &mut cfg, 0x28);
    assert!(!panel.confirm_reset);
    // Pressing R twice restores defaults.
    press(&mut panel, &mut cfg, 0x52);
    assert_eq!(press(&mut panel, &mut cfg, 0x52), Event::Changed);
    assert!((cfg.npc.blocked_opacity - 0.75).abs() < 1e-5);
    assert!(!panel.confirm_reset);
}

#[test]
fn every_row_saves_and_reloads_and_reset_preserves_file_only_options() -> anyhow::Result<()> {
    use crate::config::ConfigWatcher;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("LeonidaSub.toml");
    let manual = "[general]\ndb_dir = 'custom' # keep\n[render]\nui_font_family = 'My font'\nmax_fps = 57\n[police]\ndeployment_duration_sec = 9.0\n[npc]\nfade_in_ms = 71\n";
    std::fs::write(&file, manual)?;
    let mut watcher = ConfigWatcher::new(file.clone());
    let mut cfg = watcher.reload()?;
    let initial = toml::Table::try_from(&cfg)?;
    let mut panel = Settings::default();
    press(&mut panel, &mut cfg, 0xdc);
    for (index, page) in PAGES.iter().enumerate() {
        let view = panel.view(&cfg);
        assert_eq!(view.page, index);
        assert!(view.rows.len() <= 11);
        assert!(!view.description.is_empty());
        for (i, item) in page.iter().enumerate() {
            assert_eq!(panel.item(), *item);
            let before = cfg.clone();
            let event = match item {
                Binding(_) => {
                    press(&mut panel, &mut cfg, 0x0d); // Enter starts capture
                    panel.input(
                        Chord {
                            vk: 0x7c + i as u32,
                            mods: crate::controls::ALT,
                        },
                        &mut cfg,
                    )
                }
                Reset => {
                    assert_eq!(press(&mut panel, &mut cfg, 0x0d), Event::None);
                    press(&mut panel, &mut cfg, 0x0d)
                }
                _ => press(&mut panel, &mut cfg, 0x25), // Left arrow adjusts
            };
            assert_eq!(event, Event::Changed, "{item:?}");
            let after = toml::Table::try_from(&cfg)?;
            assert_ne!(toml::Table::try_from(&before)?, after, "{item:?}");
            watcher.persist(&before, &cfg)?;
            assert!(watcher.try_poll_reload()?.is_none());
            cfg = LeonidaConfig::load_or_default(&file)?;
            assert_eq!(toml::Table::try_from(&cfg)?, after, "{item:?}");
            press(&mut panel, &mut cfg, 0x28); // Down arrow
        }
        press(&mut panel, &mut cfg, 0x45); // E next tab
    }
    assert_eq!(panel.page, 0);
    assert_eq!(toml::Table::try_from(cfg)?, initial);
    let disk = std::fs::read_to_string(file)?;
    for line in manual.lines() {
        assert!(disk.contains(line), "{line}");
    }
    Ok(())
}

#[test]
fn police_backend_and_device_choices_cycle_in_both_directions() {
    let mut cfg = LeonidaConfig::default();
    for expected in [
        PoliceCaptionTrigger::WantedOnly,
        PoliceCaptionTrigger::Always,
        PoliceCaptionTrigger::Auto,
    ] {
        Trigger.adjust(&mut cfg, true);
        assert_eq!(cfg.police.caption_trigger, expected);
    }
    for expected in [
        RenderBackend::SingleSwapchain,
        RenderBackend::Layered,
        RenderBackend::Dcomp,
    ] {
        Backend.adjust(&mut cfg, true);
        assert_eq!(cfg.render.backend, expected);
    }
    for expected in [RenderDeviceMode::Warp, RenderDeviceMode::Hardware] {
        Device.adjust(&mut cfg, true);
        assert_eq!(cfg.render.device, expected);
    }
    for expected in [
        OverlayAnchor::BelowWanted,
        OverlayAnchor::AboveMinimap,
        OverlayAnchor::BottomRight,
        OverlayAnchor::BottomLeft,
        OverlayAnchor::TopRight,
        OverlayAnchor::TopLeft,
    ] {
        Anchor.adjust(&mut cfg, false);
        assert_eq!(cfg.police.anchor, expected);
    }
    EventTime.adjust(&mut cfg, true);
    IntelTime.adjust(&mut cfg, false);
    assert_eq!(cfg.police.major_event_duration_sec, 7.0);
    assert_eq!(cfg.police.fact_expire_sec, 44.0);
}

#[test]
fn distance_bounds_and_alt_conflicts_keep_the_panel_usable() {
    let mut cfg = LeonidaConfig::default();
    cfg.npc.max_distance_m = 1.;
    cfg.npc.fade_start_distance_m = 1.;
    Distance.adjust(&mut cfg, false);
    assert_eq!(cfg.npc.fade_start_distance_m, 0.);
    FadeDistance.adjust(&mut cfg, true);
    assert_eq!(cfg.npc.fade_start_distance_m, 0.);
    cfg.hotkeys.reload_config_vk = cfg.hotkeys.panel_vk;
    cfg.hotkeys.reload_config_mods = crate::controls::ALT;
    let mut panel = Settings::default();
    // Open -> Advanced tab (E x3) -> Up twice to Require Alt.
    for vk in [0xdc, 0x45, 0x45, 0x45, 0x26, 0x26] {
        press(&mut panel, &mut cfg, vk);
    }
    assert_eq!(panel.item(), RequireAlt);
    assert_eq!(press(&mut panel, &mut cfg, 0x0d), Event::None);
    assert!(!cfg.hotkeys.require_alt);
    assert_eq!(panel.notice, Some(M::Conflict));
}

#[test]
fn adjustments_capture_and_reset_preserve_unrelated_settings() {
    let mut cfg = LeonidaConfig::default();
    cfg.general.db_dir = Some("my-pack".into());
    cfg.police.keep_intel_until_clear = false;
    let mut panel = Settings::default();
    press(&mut panel, &mut cfg, 0xdc);
    press(&mut panel, &mut cfg, 0x45); // Appearance tab
    for _ in 0..8 {
        assert_eq!(press(&mut panel, &mut cfg, 0x25), Event::Changed);
        press(&mut panel, &mut cfg, 0x28);
    }
    assert_eq!(cfg.npc.native_subtitle_size, Size::Small);
    assert_eq!(cfg.render.ui_scale, 0.9);
    assert!(!cfg.render.outline);
    assert_eq!(cfg.render.opacity, 0.9);
    assert!(!cfg.npc.follow_native_subtitle_size);
    assert_eq!(cfg.npc.scale_multiplier, 0.9);
    assert_eq!(cfg.music.max_visible_lines, 4);
    assert!(cfg.music.show_header_card);
    press(&mut panel, &mut cfg, 0x45); // Police
    press(&mut panel, &mut cfg, 0x45); // Advanced
    for _ in 0..9 {
        assert_eq!(press(&mut panel, &mut cfg, 0x25), Event::Changed);
        press(&mut panel, &mut cfg, 0x28);
    }
    assert_eq!(cfg.render.device, RenderDeviceMode::Warp);
    assert_eq!(cfg.npc.max_distance_m, 21.0);
    assert_eq!(cfg.npc.fade_start_distance_m, 14.0);
    assert_eq!(cfg.npc.max_simultaneous, 3);
    assert!(cfg.hotkeys.require_alt);
    press(&mut panel, &mut cfg, 0x45); // Controls
    press(&mut panel, &mut cfg, 0x0d); // Enter capture
    assert!(panel.capturing);
    press(&mut panel, &mut cfg, 0x22);
    assert_eq!(panel.notice, Some(M::Conflict));
    assert_eq!(cfg.hotkeys.panel_vk, 0xdc);
    panel.input(
        Chord {
            vk: 0xbe,
            mods: crate::controls::ALT,
        },
        &mut cfg,
    );
    assert_eq!(cfg.hotkeys.panel_vk, 0xbe);
    press(&mut panel, &mut cfg, 0x26); // Up to Reset Defaults
    assert_eq!(press(&mut panel, &mut cfg, 0x0d), Event::None); // Confirm prompt
    assert_eq!(press(&mut panel, &mut cfg, 0x0d), Event::Changed); // Confirmed!
    assert_eq!(cfg.hotkeys.panel_vk, 0xdc);
    assert_eq!(cfg.render.ui_scale, 1.0);
    assert_eq!(cfg.render.device, RenderDeviceMode::Hardware);
    assert!(cfg.render.outline);
    assert_eq!(cfg.general.db_dir, Some("my-pack".into()));
    assert!(cfg.police.keep_intel_until_clear);
    assert!(!cfg.hotkeys.require_alt);
}
