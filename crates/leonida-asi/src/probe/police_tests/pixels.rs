use super::{database, put, Scanner};
use anyhow::{Context, Result};
use leonida_core::{ChannelDisplayMode, HudSnapshot, LeonidaConfig, PoliceHudState};
use leonida_db::PoliceIndex;
use leonida_render::{dcomp::draw_hud_layers, text::TextEngine, DisplayColorInfo};
use std::path::Path;
use windows::core::Interface;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateDevice, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_MAP_OPTIONS_READ,
};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;

#[derive(Default, Debug)]
struct Ink {
    nontransparent: usize,
    board_right: usize,
    board_top: usize,
    board_bottom: usize,
    board_text: Vec<usize>,
    radio_rows: usize,
    police_rows: usize,
    radio: usize,
    police: usize,
    dialogue: usize,
    radio_x: Option<(usize, usize)>,
    police_x: Option<(usize, usize)>,
    panel_y: Option<(usize, usize)>,
    tab_text: [Option<(usize, usize)>; 5],
    panel_rows: [usize; 12],
}

fn include(bounds: &mut Option<(usize, usize)>, start: usize, end: usize) {
    let (min, max) = bounds.get_or_insert((start, end));
    *min = (*min).min(start);
    *max = (*max).max(end);
}
fn save_crop(
    file: &Path,
    rgba: &[u8],
    stride: usize,
    x: std::ops::Range<usize>,
    y: std::ops::Range<usize>,
) -> Result<()> {
    let width = x.len();
    let height = y.len();
    let data: Vec<_> = rgba
        .as_chunks::<4>()
        .0
        .chunks_exact(stride)
        .skip(y.start)
        .take(height)
        .flat_map(|row| row[x.clone()].as_flattened())
        .copied()
        .collect();
    save_rgba(file, &data, width, height)
}

fn save_rgba(file: &Path, data: &[u8], width: usize, height: usize) -> Result<()> {
    let mut writer = png::Encoder::new(std::fs::File::create(file)?, width as u32, height as u32);
    writer.set_color(png::ColorType::Rgba);
    writer.set_depth(png::BitDepth::Eight);
    writer.write_header()?.write_image_data(data)?;
    Ok(())
}

// Present two crops at the same scale, with the native dialogue band left empty.
fn save_gallery(file: &Path, rgba: &[u8], w: usize, h: usize, ink: &Ink) -> Result<()> {
    let px = |v: usize| v * h / 1080;
    let width = px(1016);
    let height = px(296);
    let split = px(420);
    let top = ink
        .board_top
        .saturating_sub((height - (ink.board_bottom - ink.board_top)) / 2);
    let mut data = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let (sx, sy) = if x < split {
                (x, top + y)
            } else {
                (w / 2 - (width - split) / 2 + x - split, h + y - px(252))
            };
            let [r, g, b, a] = rgba
                .as_chunks::<4>()
                .0
                .get(sy * w + sx)
                .copied()
                .unwrap_or_default();
            let fg = u32::from(a);
            let tint = (x * 24 / width) as u32;
            let bg = [29 + tint, 38 - tint / 2, 62];
            for (v, c) in [r, g, b].into_iter().zip(bg) {
                data.push(((u32::from(v) * fg + c * (255 - fg) + 127) / 255) as u8);
            }
            data.push(255);
        }
    }
    save_rgba(file, &data, width, height)
}

type Draw<'a> = dyn Fn(&HudSnapshot, &LeonidaConfig, &str) -> Result<Ink> + 'a;
fn offscreen_hud(width: u32, height: u32) -> Result<Box<Draw<'static>>> {
    let text = TextEngine::new(None, None, None)?;
    let display = DisplayColorInfo::sdr();
    let size = D2D_SIZE_U { width, height };
    let (ctx, target, readback) = unsafe {
        let mut device = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_WARP,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        let dxgi: IDXGIDevice = device.context("WARP device missing")?.cast()?;
        let ctx =
            D2D1CreateDevice(&dxgi, None)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        let mut props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: display.swapchain_format,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            ..Default::default()
        };
        let target = ctx.CreateBitmap(size, None, 0, &props)?;
        props.bitmapOptions = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
        let readback = ctx.CreateBitmap(size, None, 0, &props)?;
        (ctx, target, readback)
    };

    Ok(Box::new(
        move |snap: &HudSnapshot, cfg: &LeonidaConfig, sample: &str| unsafe {
            ctx.SetTarget(&target);
            ctx.BeginDraw();
            ctx.Clear(Some(&D2D1_COLOR_F::default()));
            let drawn = draw_hud_layers(
                &ctx,
                &text,
                &display,
                snap,
                cfg,
                width as f32,
                height as f32,
                0.0,
            );
            ctx.EndDraw(None, None)?;
            ctx.SetTarget(None);
            drawn?;
            readback.CopyFromBitmap(None, &target, None)?;
            let mapped = readback.Map(D2D1_MAP_OPTIONS_READ)?;
            let mut ink = Ink {
                board_top: height as usize,
                ..Default::default()
            };
            let (w, h) = (width as usize, height as usize);
            let mut in_board = false;
            let export = std::env::var_os("LEONIDASUB_PREVIEW_DIR").filter(|_| !sample.is_empty());
            let mut rgba = if export.is_some() {
                vec![0u8; w * h * 4]
            } else {
                Vec::new()
            };
            let ref_y = |y: usize| y * h / 1080;
            for y in 0..h {
                let row = std::slice::from_raw_parts(
                    mapped.bits.add(y * mapped.pitch as usize).cast::<[u8; 4]>(),
                    w,
                );
                let Some(left) = row.iter().position(|p| p[3] != 0) else {
                    in_board = false;
                    continue;
                };
                let right = row.iter().rposition(|p| p[3] != 0).unwrap();
                    if let Some(view) = &snap.settings {
                        include(&mut ink.panel_y, y, y);
                    let start = ink.panel_y.unwrap().0;
                    let rows_h = (view.rows.len().max(1) as f32 * 52.0).max(320.0);
                    let panel_h = 118.0 + 18.0 + rows_h + 20.0 + 64.0;
                    let scale = (h as f32 / 1080.0)
                        .max(0.72)
                        .min(w as f32 / (1040.0 + 48.0))
                        .min(h as f32 / (panel_h + 48.0));
                    let py = (y - start) as f32 / scale;
                    // Check the tab text row (around y=92 inside the 1040px panel).
                    if (84.0..108.0).contains(&py) {
                        let width = (right - left + 1) as f32;
                        let panel_left = (w as f32 - 1040.0 * scale) * 0.5;
                        for (i, bounds) in ink.tab_text.iter_mut().enumerate() {
                            let tx = panel_left + (34.0 + i as f32 * 132.0) * scale;
                            let x0 = (tx.round() as usize).min(w);
                            let x1 = ((tx + 122.0 * scale).round() as usize).min(w);
                            if x0 < x1 {
                                let tab = &row[x0..x1];
                                if let Some(a) = tab.iter().position(|p| p[0] > 110 || p[2] > 110) {
                                    let b =
                                        tab.iter().rposition(|p| p[0] > 110 || p[2] > 110).unwrap();
                                    include(bounds, x0 + a, x0 + b);
                                }
                            }
                        }
                        // Includes subtle outer shadow margin (+12px total).
                        assert!(
                            width >= 1030.0 * scale && width <= 1060.0 * scale,
                            "width={width} scale={scale}"
                        );
                    }
                    for (i, count) in ink.panel_rows.iter_mut().take(view.rows.len()).enumerate() {
                        let row_cy = 136.0 + 52.0 * i as f32 + 26.0;
                        if (py - row_cy).abs() < 20.0 {
                            *count += row[left..w / 2]
                                .iter()
                                .filter(|p| p[2] > 110 || p[1] > 110)
                                .count();
                        }
                    }
                }
                let activity = if right < w / 3 || left >= w * 2 / 3 {
                    if !in_board {
                        ink.board_text.push(0);
                    }
                    in_board = true;
                    ink.board_right = ink.board_right.max(right + 1);
                    ink.board_bottom = y + 1;
                    ink.board_top = ink.board_top.min(y);
                    ink.board_text.last_mut().unwrap()
                } else if y < ref_y(942) {
                    ink.radio_rows += 1;
                    include(&mut ink.radio_x, left, right);
                    &mut ink.radio
                } else if y > ref_y(1009) {
                    ink.police_rows += 1;
                    include(&mut ink.police_x, left, right);
                    &mut ink.police
                } else {
                    ink.dialogue += 1;
                    &mut ink.dialogue
                };
                for (x, [b, g, r, a]) in row.iter().copied().enumerate().take(right + 1).skip(left)
                {
                    if a == 0 {
                        continue;
                    }
                    ink.nontransparent += 1;
                    if r > 156 && g > 156 && b > 156 {
                        *activity += 1;
                    }
                    if export.is_some() {
                        let straight = |c: u8| ((u32::from(c) * 255) / u32::from(a)).min(255) as u8;
                        let offset = (y * w + x) * 4;
                        rgba[offset..offset + 4].copy_from_slice(&[
                            straight(r),
                            straight(g),
                            straight(b),
                            a,
                        ]);
                    }
                }
            }
            readback.Unmap()?;
            if let Some(dir) = export {
                let dir = Path::new(&dir);
                std::fs::create_dir_all(dir)?;
                if snap.settings.is_some() {
                    let crop = rgba.as_chunks::<4>().0;
                    let start = crop.iter().position(|p| p[3] > 0).context("empty panel")? / w;
                    let end = crop.iter().rposition(|p| p[3] > 0).unwrap() / w + 1;
                    let row = &crop[(start + end) / 2 * w..][..w];
                    let left = row
                        .iter()
                        .position(|p| p[3] > 0)
                        .context("empty panel row")?;
                    let right = row.iter().rposition(|p| p[3] > 0).unwrap() + 1;
                    save_crop(
                        &dir.join(format!("{sample}-{h}p.png")),
                        &rgba,
                        w,
                        left..right,
                        start..end,
                    )?;
                    return Ok(ink);
                }
                if sample == "dispatch-dual"
                    && ink.board_right > 0
                    && ink.board_bottom - ink.board_top < ref_y(296)
                {
                    save_gallery(&dir.join(format!("gallery-{h}p.png")), &rgba, w, h, &ink)?;
                }
                let board = dir.join(format!("{sample}-{h}p.png"));
                let padding = ref_y(14);
                if ink.board_right > 0 {
                    save_crop(
                        &board,
                        &rgba,
                        w,
                        ref_y(14)..(ink.board_right + padding).min(w),
                        ink.board_top.saturating_sub(padding)..ink.board_bottom + padding,
                    )?;
                }
                if ink.police > 0 {
                    save_crop(
                        &dir.join(format!("{sample}-captions-{h}p.png")),
                        &rgba,
                        w,
                        w / 5..w * 4 / 5,
                        ref_y(814)..h,
                    )?;
                    save_crop(
                        &dir.join(format!("{sample}-screen-{h}p.png")),
                        &rgba,
                        w,
                        0..w,
                        0..h,
                    )?;
                }
            }
            Ok(ink)
        },
    ))
}

fn settings() -> LeonidaConfig {
    let mut cfg = LeonidaConfig::default();
    cfg.police.show_status_card = true;
    cfg.police.show_major_event_banner = true;
    cfg
}

fn preview() -> HudSnapshot {
    let mut frame = HudSnapshot {
        visible: true,
        ..Default::default()
    };
    super::fill_smoke_preview_snapshot(&mut frame, super::NativeSubtitleSize::Medium);
    frame
}

fn frame(state: &PoliceHudState) -> HudSnapshot {
    HudSnapshot {
        visible: true,
        police: state.clone(),
        ..Default::default()
    }
}

#[test]
fn settings_pages_draw_without_subtitles_in_english() -> Result<()> {
    use leonida_core::{controls::Chord, panel::Settings};
    for (w, h) in [(1280, 720), (1920, 1080), (3840, 2160)] {
        let render = offscreen_hud(w, h)?;
        let mut cfg = settings();
        cfg.general.enabled = false;
        let mut panel = Settings::default();
        for (name, keys) in [
            ("subtitles", &[0xdc, 0x27, 0x28, 0x28][..]),
            ("appearance", &[0x45, 0x28, 0x28, 0x27]),
            ("police", &[0x45, 0x28]),
            ("advanced", &[0x45]),
            ("shortcuts", &[0x45, 0x28, 0x28, 0x28]),
            ("conflict", &[0x0d, 0x26]),
        ] {
            for &vk in keys {
                panel.input(Chord { vk, mods: 0 }, &mut cfg);
            }
            let snap = HudSnapshot {
                settings: Some(panel.view(&cfg)),
                ..Default::default()
            };
            let n = snap.settings.as_ref().unwrap().rows.len();
            let ink = render(&snap, &cfg, &format!("settings-en-{name}"))?;
            let (top, bottom) = ink.panel_y.context("empty settings page")?;
            assert!(
                top >= 8 && bottom + 8 < h as usize,
                "top={top} bottom={bottom} h={h}"
            );
            assert!(
                ink.panel_rows[..n].iter().all(|count| *count > 50),
                "{ink:?}"
            );
            for bounds in &ink.tab_text {
                let (l, r) = bounds.context("empty tab")?;
                assert!(r > l, "{ink:?}");
            }
            if name == "advanced" && h >= 1080 {
                for scale in [0.5, 2.5] {
                    let mut scaled = cfg.clone();
                    scaled.render.ui_scale = scale;
                    let other = render(&snap, &scaled, "")?;
                    assert_eq!(other.panel_y, ink.panel_y);
                    assert_eq!(other.tab_text, ink.tab_text);
                    assert_eq!(other.panel_rows, ink.panel_rows);
                }
            }
            assert!(ink.nontransparent > (w * h / 8) as usize, "{ink:?}");
        }
        assert_eq!(render(&HudSnapshot::default(), &cfg, "")?.nontransparent, 0);
    }
    Ok(())
}

#[test]
fn police_wanted_and_scanner_frames_draw_and_clear() -> Result<()> {
    let render = offscreen_hud(1920, 1080)?;
    let mut cfg = settings();
    let mut scanner = Scanner::new();
    let idle = render(&frame(scanner.tick(2, None, 0.08)), &cfg, "")?;
    assert_eq!(idle.nontransparent, 0, "{idle:?}");
    let mut db = database();
    db.police.tracks[0].ui_annotation = None;
    if let Some(root) = std::env::var_os("LEONIDASUB_TEST_DB_DIR") {
        db.police = PoliceIndex::load(&Path::new(&root).join("police"), "zh-Hans")?;
    }
    let snap = frame(scanner.tick(2, Some(&db), 0.08));
    assert!(!snap.police.caption_source.trim().is_empty());
    let combined = render(&snap, &cfg, "")?;
    assert!(combined.board_text.is_empty(), "{combined:?}");
    assert!(
        combined.police > 0 && combined.radio == 0 && combined.dialogue == 0,
        "{combined:?}"
    );
    assert_eq!(
        render(&frame(scanner.tick(0, Some(&db), 0.08)), &cfg, "")?.nontransparent,
        0
    );
    put(&mut scanner.player, 0x1c8, 2_169_256u32.to_le_bytes());
    let ambient = frame(scanner.tick(0, Some(&db), 0.08));
    assert_eq!(render(&ambient, &cfg, "")?.nontransparent, 0);
    scanner.cfg.police.caption_trigger = leonida_core::PoliceCaptionTrigger::Always;
    put(&mut scanner.player, 0x1c8, 2_169_257u32.to_le_bytes());
    let snap = frame(scanner.tick(0, Some(&db), 0.08));
    let standalone = render(&snap, &cfg, "")?;
    assert!(standalone.police > 0 && standalone.board_text.is_empty() && standalone.radio == 0);
    cfg.police.display = ChannelDisplayMode::Off;
    assert_eq!(render(&snap, &cfg, "")?.nontransparent, 0);
    Ok(())
}

#[test]
fn dispatch_vehicle_rows_keep_model_and_year_visible() -> Result<()> {
    for (w, h) in [(1280, 720), (1920, 1080), (3840, 2160)] {
        let render = offscreen_hud(w, h)?;
        let vehicle = "Driving · Silver gray · 2000s · Four-door sedan · Hurricane GT 350";
        let state = PoliceHudState {
            visible: true,
            card_alpha: 1.0,
            mobility_text: Some(vehicle.into()),
            ..Default::default()
        };
        let ink = render(&frame(&state), &settings(), "dispatch-vehicle-en")?;
        assert_eq!(ink.board_text.len(), 1, "{ink:?}");
        assert!(ink.board_text[0] > 0 && ink.board_right < w as usize / 3);
        assert_eq!(ink.dialogue + ink.police + ink.radio, 0);
    }
    Ok(())
}

#[test]
fn retained_reports_draw_after_five_minutes_and_clear_with_the_pursuit() -> Result<()> {
    let render = offscreen_hud(1920, 1080)?;
    let mut scanner = Scanner::new();
    scanner.cfg.police.show_status_card = true;
    scanner.cfg.police.show_major_event_banner = true;
    let mut db = database();
    db.police.tracks[0].ui_annotation = Some(
        r#"{
            "visual":{"state":"lost","headline":"Visual lost"},
            "location":"Ocean Drive",
            "mobility":"Driving · Silver coupe",
            "threat_tags":["High-speed evasion"],
            "deployments":[{"unit_label":"Patrol car","stage_label":"On scene","is_urgent":true}],
            "major_event":{"title":"Backup requested"}
        }"#
        .into(),
    );
    scanner.tick(2, Some(&db), 0.08);
    put(&mut scanner.scanner, 0x260, 0u16.to_le_bytes());
    let state = scanner.tick(2, Some(&db), 301.0);
    assert!(state.card_alpha > 0.0 && !state.major_event.visible && !state.caption_visible);
    assert_eq!(state.deployments.len(), 1);
    let cfg = settings();
    let ink = render(&frame(state), &cfg, "retained")?;
    assert_eq!(ink.board_text.len(), 1, "{ink:?}");
    assert!(ink.board_text[0] > 0 && ink.board_top > 162 && ink.board_bottom < 748);
    assert_eq!(ink.police + ink.dialogue + ink.radio, 0);
    let clean = render(&frame(scanner.tick(0, Some(&db), 0.08)), &cfg, "")?;
    assert_eq!(clean.nontransparent, 0);
    Ok(())
}

#[test]
fn radio_and_dispatch_surround_dialogue_while_the_board_stays_clear_of_native_bars() -> Result<()> {
    let snap = preview();
    for (w, h) in [(1920, 1080), (3840, 2160)] {
        let render = offscreen_hud(w, h)?;
        let cfg = settings();
        let ink = render(&snap, &cfg, "dispatch")?;
        assert_eq!(ink.board_text.len(), 2, "{ink:?}");
        assert!(ink.board_text.iter().all(|n| *n > 0));
        assert!(ink.board_top > h as usize * 14 / 100 && ink.board_bottom < h as usize * 7 / 10);
        assert!(
            ink.radio > 0 && ink.police > 0 && ink.dialogue == 0,
            "{ink:?}"
        );
        for (x0, x1) in [ink.radio_x.unwrap(), ink.police_x.unwrap()] {
            assert!((x0 + x1).abs_diff(w as usize) < w as usize / 50, "{ink:?}");
        }
    }
    Ok(())
}

#[test]
fn car_radio_and_dispatch_use_the_same_type_size_for_matching_lines() -> Result<()> {
    let mut snap = preview();
    let mut cfg = settings();
    snap.radio_caption.speaker = Some("Dispatch".into());
    snap.radio_caption.source = snap.police.caption_source.clone();
    let render = offscreen_hud(1920, 1080)?;
    cfg.radio.display = ChannelDisplayMode::On;
    cfg.police.display = ChannelDisplayMode::On;
    let ink = render(&snap, &cfg, "")?;
    assert_eq!(ink.dialogue, 0);
    assert!(ink.radio_rows.abs_diff(ink.police_rows) <= 2, "{ink:?}");
    let (l1, r1) = ink.radio_x.unwrap();
    let (l2, r2) = ink.police_x.unwrap();
    assert!(l1.abs_diff(l2) <= 1 && r1.abs_diff(r2) <= 1, "{ink:?}");
    Ok(())
}

#[test]
fn dense_dispatch_respects_safe_areas_and_yields_to_lyrics() -> Result<()> {
    use leonida_core::config::OverlayAnchor::*;
    let mut snap = preview();
    snap.police.suspects.push(snap.police.suspects[0].clone());
    snap.police.suspects[1].label = "Suspect B".into();
    snap.police.suspects_count_label = Some("2 suspects".into());
    snap.police.deployments = vec![snap.police.deployments[0].clone(); 5];
    snap.police.location_text = Some("Ocean Drive · North intersection · Signal lost ".repeat(2));
    let mut cfg = settings();
    cfg.radio.display = ChannelDisplayMode::Off;
    cfg.police.show_caption = false;
    let (width, height) = (1366, 768);
    let render = offscreen_hud(width, height)?;
    for anchor in [
        TopLeft,
        BottomLeft,
        TopRight,
        BottomRight,
        AboveMinimap,
        BelowWanted,
    ] {
        cfg.police.anchor = anchor;
        for side_busy in [false, true] {
            snap.lyrics.visible = side_busy;
            for scale in [0.5, 1.0, 2.5] {
                cfg.render.ui_scale = scale;
                let ink = render(&snap, &cfg, "")?;
                let right = !side_busy && matches!(anchor, TopRight | BottomRight | BelowWanted);
                assert_eq!(
                    ink.board_right > width as usize / 2,
                    right,
                    "{anchor:?} {side_busy} {ink:?}"
                );
                assert_eq!(ink.board_text.len(), 2, "{anchor:?} {ink:?}");
                let min_top = if right { 0.26 } else { 0.155 };
                let limit = if anchor == AboveMinimap { 0.655 } else { 0.69 };
                assert!(
                    ink.board_top + 1 >= (min_top * height as f32) as usize,
                    "{anchor:?} {ink:?}"
                );
                assert!(
                    ink.board_bottom <= (limit * height as f32) as usize + 1,
                    "{anchor:?} {ink:?}"
                );
                assert!(ink.radio == 0 && ink.police == 0 && ink.dialogue == 0);
            }
        }
    }
    Ok(())
}

#[test]
fn board_banner_and_dispatch_visibility_are_independent() -> Result<()> {
    let render = offscreen_hud(1280, 720)?;
    let frame = preview();
    let mut cfg = settings();
    cfg.police.show_caption = false;
    let ink = render(&frame, &cfg, "")?;
    assert_eq!(ink.board_text.len(), 2);
    assert!(ink.police == 0 && ink.radio > 0);
    cfg.police.show_caption = true;
    cfg.police.show_status_card = false;
    cfg.police.show_major_event_banner = false;
    cfg.radio.display = ChannelDisplayMode::Off;
    let ink = render(&frame, &cfg, "")?;
    assert!(ink.police > 0 && ink.board_text.is_empty() && ink.radio == 0);
    Ok(())
}

#[test]
fn long_lines_leave_story_subtitles_unpainted() -> Result<()> {
    let mut snap = preview();
    let mut cfg = settings();
    cfg.police.display = ChannelDisplayMode::On;
    cfg.radio.display = ChannelDisplayMode::On;
    snap.native_subtitle_size = super::NativeSubtitleSize::Large;
    snap.police.caption_source = snap.police.caption_source.repeat(4);
    snap.radio_caption.source = snap.radio_caption.source.repeat(4);
    for (w, h) in [(1280, 720), (1024, 768), (2560, 1080)] {
        let render = offscreen_hud(w, h)?;
        for scale in [0.5, 1.0, 2.5] {
            cfg.render.ui_scale = scale;
            let ink = render(&snap, &cfg, "")?;
            assert_eq!(ink.dialogue, 0, "{w}x{h} at {scale}: {ink:?}");
            assert!(ink.radio > 0 && ink.police > 0, "{ink:?}");
        }
    }
    Ok(())
}

#[test]
fn native_wanted_levels_never_draw_or_change_the_board() -> Result<()> {
    let render = offscreen_hud(1920, 1080)?;
    let cfg = settings();
    let mut state = PoliceHudState {
        visible: true,
        card_alpha: 1.0,
        ..Default::default()
    };
    let mut reference = None;
    for level in 1..=6 {
        state.wanted_level = level;
        state.location_text = None;
        let ink = render(&frame(&state), &cfg, "")?;
        assert_eq!(ink.nontransparent, 0, "{ink:?}");
        state.location_text = Some("Pier".into());
        let report = render(&frame(&state), &cfg, "")?;
        assert_eq!(report.board_text.len(), 1);
        assert!(report.board_text[0] > 0);
        assert_eq!(
            reference.get_or_insert(report.board_text.clone()),
            &report.board_text
        );
    }
    Ok(())
}

#[test]
fn dialogue_history_renders_brief_glass_within_16_9_safe_zone() -> Result<()> {
    use leonida_core::config::HistorySide;
    use leonida_core::history::DialogueHistory;

    let cases: &[(u32, u32, &str, HistorySide, bool, bool, bool)] = &[
        (3440, 1440, "history-normal-3440x1440", HistorySide::Right, false, false, false),
        (3440, 1440, "history-enlarged-3440x1440", HistorySide::Right, true, false, false),
        (3440, 1440, "history-clean-3440x1440", HistorySide::Right, false, true, false),
        (3440, 1440, "history-left-3440x1440", HistorySide::Left, false, false, true),
        (1920, 1080, "history-normal-1920x1080", HistorySide::Right, false, false, false),
        (1920, 1080, "history-enlarged-1920x1080", HistorySide::Right, true, false, false),
        (1920, 1080, "history-clean-1920x1080", HistorySide::Right, false, true, false),
    ];

    let mut normal_3440_w = 0usize;
    let mut normal_3440_h = 0usize;

    let text = TextEngine::new(None, None, None)?;
    let display = DisplayColorInfo::sdr();
    let export_dir = std::env::var_os("LEONIDASUB_PREVIEW_DIR").map(std::path::PathBuf::from);
    if let Some(ref d) = export_dir {
        std::fs::create_dir_all(d)?;
    }

    for &(w, h, name, side, enlarged, clean, controller) in cases {
        let size = D2D_SIZE_U { width: w, height: h };
        let (ctx, target, readback) = unsafe {
            let mut device = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
            let dxgi: IDXGIDevice = device.context("WARP device missing")?.cast()?;
            let ctx = D2D1CreateDevice(&dxgi, None)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let mut props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: display.swapchain_format,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                ..Default::default()
            };
            let target = ctx.CreateBitmap(size, None, 0, &props)?;
            props.bitmapOptions = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
            let readback = ctx.CreateBitmap(size, None, 0, &props)?;
            (ctx, target, readback)
        };

        let mut cfg = LeonidaConfig::default();
        cfg.general.enabled = false;
        cfg.history.side = side;
        let snap = HudSnapshot {
            visible: false,
            history: Some(DialogueHistory::sample_view(
                side, enlarged, clean, controller,
            )),
            ..Default::default()
        };

        unsafe {
            ctx.SetTarget(&target);
            ctx.BeginDraw();
            ctx.Clear(Some(&D2D1_COLOR_F::default()));
            let drawn = draw_hud_layers(
                &ctx,
                &text,
                &display,
                &snap,
                &cfg,
                w as f32,
                h as f32,
                0.0,
            );
            ctx.EndDraw(None, None)?;
            ctx.SetTarget(None);
            drawn?;
            readback.CopyFromBitmap(None, &target, None)?;
            let mapped = readback.Map(D2D1_MAP_OPTIONS_READ)?;

            let (wu, hu) = (w as usize, h as usize);
            let mut min_x = wu;
            let mut max_x = 0usize;
            let mut min_y = hu;
            let mut max_y = 0usize;
            let mut painted = 0usize;
            let mut rgba = if export_dir.is_some() {
                vec![0u8; wu * hu * 4]
            } else {
                Vec::new()
            };

            for y in 0..hu {
                let row = std::slice::from_raw_parts(
                    mapped.bits.add(y * mapped.pitch as usize).cast::<[u8; 4]>(),
                    wu,
                );
                for (x, &[b, g, r, a]) in row.iter().enumerate() {
                    if a > 0 {
                        painted += 1;
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                    if export_dir.is_some() {
                        // Composite onto a subtle warm-twilight street backdrop for clear inspection.
                        let fg = u32::from(a);
                        let sr = if a > 0 {
                            ((u32::from(r) * 255) / fg).min(255)
                        } else {
                            0
                        };
                        let sg = if a > 0 {
                            ((u32::from(g) * 255) / fg).min(255)
                        } else {
                            0
                        };
                        let sb = if a > 0 {
                            ((u32::from(b) * 255) / fg).min(255)
                        } else {
                            0
                        };
                        let bg_r = 46 + (y * 18 / hu) as u32;
                        let bg_g = 40 + (x * 10 / wu) as u32;
                        let bg_b = 58 + (y * 22 / hu) as u32;
                        let off = (y * wu + x) * 4;
                        rgba[off] = ((sr * fg + bg_r * (255 - fg) + 127) / 255) as u8;
                        rgba[off + 1] = ((sg * fg + bg_g * (255 - fg) + 127) / 255) as u8;
                        rgba[off + 2] = ((sb * fg + bg_b * (255 - fg) + 127) / 255) as u8;
                        rgba[off + 3] = 255;
                    }
                }
            }
            readback.Unmap()?;

            assert!(painted > 10_000, "{name}: panel barely drew ({painted} px)");
            let pw = max_x - min_x + 1;
            let ph = max_y - min_y + 1;

            if w == 3440 && h == 1440 {
                match side {
                    HistorySide::Right => {
                        assert!(
                            max_x <= 2955,
                            "{name}: right edge {max_x} crossed x=2955 cash HUD bound!"
                        );
                        assert!(min_x >= 440, "{name}: left edge {min_x} crossed 16:9 left bound");
                        if !enlarged && !clean {
                            normal_3440_w = pw;
                            normal_3440_h = ph;
                            assert!(
                                max_x >= 2950,
                                "{name}: right edge {max_x} should sit flush with x=2955"
                            );
                        } else if enlarged {
                            assert!(
                                pw > normal_3440_w + 200,
                                "{name}: enlarged width {pw} not wider than normal {normal_3440_w}"
                            );
                        } else if clean {
                            assert!(
                                ph < normal_3440_h,
                                "{name}: clean height {ph} should shrink-wrap below normal {normal_3440_h}"
                            );
                        }
                    }
                    HistorySide::Left => {
                        assert!(
                            min_x >= 485,
                            "{name}: left edge {min_x} crossed x=485 health HUD bound!"
                        );
                        assert!(max_x <= 3000, "{name}: right edge {max_x} crossed 16:9 right bound");
                    }
                }
            } else if w == 1920 && h == 1080 {
                let expected_right = 1920 - 34;
                assert!(
                    max_x <= expected_right,
                    "{name}: right edge {max_x} exceeded {expected_right}"
                );
            }

            if let Some(ref d) = export_dir {
                save_rgba(&d.join(format!("{name}-full.png")), &rgba, wu, hu)?;
                let pad = 24usize;
                let cx0 = min_x.saturating_sub(pad);
                let cx1 = (max_x + pad + 1).min(wu);
                let cy0 = min_y.saturating_sub(pad);
                let cy1 = (max_y + pad + 1).min(hu);
                save_crop(&d.join(format!("{name}.png")), &rgba, wu, cx0..cx1, cy0..cy1)?;
            }
        }
    }
    Ok(())
}
