//! Swapchain-free DirectComposition + Direct2D 1.1 + DirectWrite renderer (CPU WARP default).
//!
//! Visual tree layout:
//! - `root_visual` (attached/detached on `dcomp_target`)
//!   - `hud_visual` (bound to sparse `IDCompositionVirtualSurface`: radio, police, settings, probe)
//!   - `lyrics_tree` (independent `IDCompositionSurface` slots with GPU-animated scrolling)
//!   - `overhead_slots[0..4]` (independent compact `IDCompositionSurface` slots for 3D NPC captions)

use crate::hdr::{detect_display_color_info, DisplayColorInfo};
use crate::lyrics::{
    draw_contrast_veil, draw_lyrics_header, header_visible, panel_visible, select_lyric_lines,
    LyricMeasureInput, LyricsWindow, LYRICS_FAST_SCROLL_DURATION_SEC, LYRICS_OPACITY_DURATION_SEC,
    LYRICS_SCROLL_DURATION_SEC,
};
use crate::overhead::{
    compute_overhead_font_px, draw_overhead_styled, mist_radii, overhead_backdrop_metrics,
    overhead_layout_gap, select_overhead_lines, solve_overhead_layout_ex, OverheadAnimator,
    OverheadBoxInput, OverheadLayout, MAX_DISTANCE_SCALE, OVERHEAD_MAX_BOX_W_1080P,
};
use crate::police::{draw_tactical_board, PoliceView};
use crate::radio::Broadcasts;
use crate::text::{outline_color, TextAlign, TextEngine};
use anyhow::{Context, Result};
use leonida_core::config::{
    ChannelDisplayMode, LeonidaConfig, MusicLyricsConfig, NpcCaptionStyle, RenderDeviceMode,
};
use leonida_core::snapshot::{HudSnapshot, LyricsPanelState};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Instant;
use windows::core::Interface;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, D2D1_ANTIALIAS_MODE_ALIASED,
    D2D1_FACTORY_TYPE_SINGLE_THREADED,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice2, IDCompositionAnimation, IDCompositionDesktopDevice,
    IDCompositionDevice, IDCompositionEffectGroup, IDCompositionScaleTransform,
    IDCompositionSurface, IDCompositionTarget, IDCompositionVirtualSurface, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory2,
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_DRIVER_INTERNAL_ERROR,
};

const MAX_OVERHEAD_SLOTS: usize = 4;
const MAX_OVERHEAD_SURFACE_W: u32 = 1280;
const MAX_OVERHEAD_SURFACE_H: u32 = 768;

const MAX_LYRICS_LINE_SLOTS: usize = 9;
const MAX_LYRICS_LINE_SURFACE_W: u32 = 1536;
const MAX_LYRICS_LINE_SURFACE_H: u32 = 640;

const OVERHEAD_POS_EPSILON: f32 = 0.05;
const OVERHEAD_ALPHA_EPSILON: f32 = 0.005;
const OVERHEAD_SCALE_EPSILON: f32 = 0.001;

/// Draw into a DirectComposition surface using the `ID2D1DeviceContext` returned by `BeginDraw`.
/// Per Microsoft Learn, that context is already inside a draw bracket — do NOT call
/// `ctx.BeginDraw()` or `ctx.EndDraw()` manually, and always drop `ctx` before `surface.EndDraw()`.
fn draw_on_surface<R>(
    surface: &IDCompositionSurface,
    width: u32,
    height: u32,
    draw_fn: impl FnOnce(&ID2D1DeviceContext) -> Result<R>,
) -> Result<R> {
    let mut offset_pt = POINT::default();
    let ctx: ID2D1DeviceContext = unsafe { surface.BeginDraw(None, &mut offset_pt) }
        .context("IDCompositionSurface::BeginDraw failed")?;
    let res = {
        unsafe {
            ctx.SetTransform(&Matrix3x2::translation(
                offset_pt.x as f32,
                offset_pt.y as f32,
            ));
            ctx.PushAxisAlignedClip(
                &D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: width as f32,
                    bottom: height as f32,
                },
                D2D1_ANTIALIAS_MODE_ALIASED,
            );
            ctx.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
        }
        let out = draw_fn(&ctx);
        unsafe {
            ctx.PopAxisAlignedClip();
            ctx.SetTransform(&Matrix3x2::identity());
        }
        out
    };
    drop(ctx);
    unsafe {
        surface
            .EndDraw()
            .context("IDCompositionSurface::EndDraw failed")?;
    }
    res
}

/// Helper to create a Cubic Ease-Out DComp animation: `f(t) = start + Δ * (1 - (1 - t/T)^3)`.
unsafe fn create_cubic_ease_out(
    dcomp: &IDCompositionDesktopDevice,
    start: f32,
    end: f32,
    dur_sec: f64,
) -> Result<IDCompositionAnimation> {
    let anim = dcomp.CreateAnimation()?;
    let d = end - start;
    let t = dur_sec.max(0.016) as f32;
    let c1 = 3.0 * d / t;
    let c2 = -3.0 * d / (t * t);
    let c3 = d / (t * t * t);
    anim.AddCubic(0.0, start, c1, c2, c3)?;
    anim.End(dur_sec.max(0.016), end)?;
    Ok(anim)
}

#[inline]
fn eval_cubic_ease_out(
    start: f32,
    end: f32,
    start_time: Instant,
    dur_sec: f64,
    now: Instant,
) -> f32 {
    if dur_sec <= 1e-6 {
        return end;
    }
    let u =
        (now.saturating_duration_since(start_time).as_secs_f64() / dur_sec).clamp(0.0, 1.0) as f32;
    let inv = 1.0 - u;
    start + (end - start) * (1.0 - inv * inv * inv)
}

struct LyricsHashes {
    track: u64,
    chrome: u64,
    state: u64,
}

impl LyricsHashes {
    fn new(
        panel: &LyricsPanelState,
        window: &LyricsWindow<'_>,
        cfg: &LeonidaConfig,
        size: (u32, u32),
        white_scale: f32,
        alpha: f32,
    ) -> Self {
        let mut hash = DefaultHasher::new();
        panel.station_name.hash(&mut hash);
        panel.track_title.hash(&mut hash);
        panel.artist.hash(&mut hash);
        panel.duration_sec.to_bits().hash(&mut hash);
        let track = hash.finish();

        size.hash(&mut hash);
        white_scale.to_bits().hash(&mut hash);
        cfg.render.ui_scale.to_bits().hash(&mut hash);
        cfg.render.outline.hash(&mut hash);
        cfg.music.width_px.to_bits().hash(&mut hash);
        cfg.music.right_margin_px.to_bits().hash(&mut hash);
        cfg.music.show_header_card.hash(&mut hash);
        window.lines.is_empty().hash(&mut hash);
        let chrome = hash.finish();

        cfg.music.max_visible_lines.hash(&mut hash);
        (cfg.music.display as u8).hash(&mut hash);
        alpha.to_bits().hash(&mut hash);
        window.anchor.hash(&mut hash);
        window.active.hash(&mut hash);
        for line in window.lines {
            line.index.hash(&mut hash);
            line.source.hash(&mut hash);
        }
        Self {
            track,
            chrome,
            state: hash.finish(),
        }
    }
}

struct LyricsViewport {
    hud_scale: f32,
    pad_x: f32,
    pad_y: f32,
    panel_x: f32,
    panel_w: f32,
    lyrics_y: f32,
    lyrics_h: f32,
    veil_left: f32,
    veil_top: f32,
    veil_bottom: f32,
}

impl LyricsViewport {
    fn new(
        w: f32,
        h: f32,
        ui_scale: f32,
        music: &MusicLyricsConfig,
        header: bool,
        has_lines: bool,
    ) -> Self {
        // Match the right-side HUD lane above the radio caption band.
        let top = (h * 0.26).ceil();
        let bottom = (h * 0.69).floor();
        let room = (bottom - top).max(1.0);
        let header_pad = if header { 104.0 } else { 24.0 };
        let footer_pad = 24.0;
        let desired = (w / 1920.0).min(h / 1080.0) * ui_scale.clamp(0.5, 2.5);
        let hud_scale = desired.min(room / (header_pad + 260.0 + footer_pad));
        let pad_x = (8.0 * hud_scale).ceil();
        let pad_y = (6.0 * hud_scale).ceil();
        let max_panel_w = (w * 0.33).min(MAX_LYRICS_LINE_SURFACE_W as f32) - 2.0 * pad_x;
        let panel_w = (music.width_px.max(280.0) * hud_scale)
            .min(max_panel_w)
            .max(1.0);
        let margin = (music.right_margin_px * hud_scale)
            .clamp(pad_x, (w * 0.33 - panel_w - pad_x).max(pad_x));
        let panel_x = w - margin - panel_w;
        let header_h = if header {
            // DirectWrite enforces an 8px font minimum, even at the smallest UI scale.
            (header_pad * hud_scale).max(2.0 * 8.0 * 2.4 + 27.0 * hud_scale)
        } else {
            header_pad * hud_scale
        };
        let lyrics_y = (h * 0.32)
            .min(bottom - (260.0 + footer_pad) * hud_scale)
            .max(top + header_h);
        let lyrics_h = if has_lines {
            (h * 0.34)
                .max(260.0 * hud_scale)
                .min(bottom - lyrics_y - footer_pad * hud_scale)
                .max(1.0)
        } else {
            0.0
        };
        let veil_left = (panel_x - 36.0 * hud_scale).max(0.0);
        let veil_top = (lyrics_y - header_h).max(top);
        let veil_bottom = (lyrics_y + lyrics_h + footer_pad * hud_scale).min(bottom);
        Self {
            hud_scale,
            pad_x,
            pad_y,
            panel_x,
            panel_w,
            lyrics_y,
            lyrics_h,
            veil_left,
            veil_top,
            veil_bottom,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LyricsLineCacheKey {
    outline: bool,
    track_hash: u64,
    line_index: usize,
    text_hash: u64,
    is_active: bool,
    white_scale_bits: u32,
    panel_w_bits: u32,
    hud_scale_bits: u32,
}

struct LyricsLineSlot {
    visual: IDCompositionVisual,
    effect_group: IDCompositionEffectGroup,
    scale_transform: IDCompositionScaleTransform,
    surface: Option<IDCompositionSurface>,
    surface_w: u32,
    surface_h: u32,
    bound_key: Option<(u64, usize)>,
    cache_key: Option<LyricsLineCacheKey>,
    visible: bool,
    has_state: bool,
    y_start: f32,
    y_end: f32,
    y_time: Instant,
    y_dur: f64,
    op_start: f32,
    op_end: f32,
    op_time: Instant,
    op_dur: f64,
    sc_start: f32,
    sc_end: f32,
    sc_time: Instant,
    sc_dur: f64,
}

impl LyricsLineSlot {
    fn new(dcomp: &IDCompositionDesktopDevice) -> Result<Self> {
        let visual: IDCompositionVisual = unsafe { dcomp.CreateVisual() }
            .context("CreateVisual(lyrics_line) failed")?
            .cast()?;
        let effect_group = unsafe { dcomp.CreateEffectGroup() }
            .context("CreateEffectGroup(lyrics_line) failed")?;
        let scale_transform = unsafe { dcomp.CreateScaleTransform() }
            .context("CreateScaleTransform(lyrics_line) failed")?;
        unsafe {
            effect_group.SetOpacity2(0.0)?;
            visual.SetEffect(&effect_group)?;
            visual.SetTransform(&scale_transform)?;
        }
        let now = Instant::now();
        Ok(Self {
            visual,
            effect_group,
            scale_transform,
            surface: None,
            surface_w: 0,
            surface_h: 0,
            bound_key: None,
            cache_key: None,
            visible: false,
            has_state: false,
            y_start: 0.0,
            y_end: 0.0,
            y_time: now,
            y_dur: 0.0,
            op_start: 0.0,
            op_end: 0.0,
            op_time: now,
            op_dur: 0.0,
            sc_start: 1.0,
            sc_end: 1.0,
            sc_time: now,
            sc_dur: 0.0,
        })
    }

    fn hide(&mut self) -> Result<bool> {
        if !self.visible {
            return Ok(false);
        }
        unsafe {
            self.effect_group.SetOpacity2(0.0)?;
            self.visual.SetContent(None)?;
        }
        self.visible = false;
        self.bound_key = None;
        self.cache_key = None;
        self.has_state = false;
        Ok(true)
    }
}

struct LyricsVisualTree {
    root_visual: IDCompositionVisual,
    root_effect: IDCompositionEffectGroup,
    chrome_visual: IDCompositionVisual,
    chrome_surface: Option<IDCompositionSurface>,
    chrome_w: u32,
    chrome_h: u32,
    chrome_cache_hash: u64,
    viewport_visual: IDCompositionVisual,
    line_slots: Vec<LyricsLineSlot>,
    visible: bool,
    last_state_hash: u64,
    last_active_index: Option<usize>,
    last_active_change: Instant,
}

impl LyricsVisualTree {
    fn new(dcomp: &IDCompositionDesktopDevice) -> Result<Self> {
        let root_visual: IDCompositionVisual = unsafe { dcomp.CreateVisual() }
            .context("CreateVisual(lyrics_root) failed")?
            .cast()?;
        let root_effect = unsafe { dcomp.CreateEffectGroup() }
            .context("CreateEffectGroup(lyrics_root) failed")?;
        let chrome_visual: IDCompositionVisual = unsafe { dcomp.CreateVisual() }
            .context("CreateVisual(lyrics_chrome) failed")?
            .cast()?;
        let viewport_visual: IDCompositionVisual = unsafe { dcomp.CreateVisual() }
            .context("CreateVisual(lyrics_viewport) failed")?
            .cast()?;

        let mut line_slots = Vec::with_capacity(MAX_LYRICS_LINE_SLOTS);
        for _ in 0..MAX_LYRICS_LINE_SLOTS {
            line_slots.push(LyricsLineSlot::new(dcomp)?);
        }

        unsafe {
            root_effect.SetOpacity2(0.0)?;
            root_visual.SetEffect(&root_effect)?;
            root_visual.AddVisual(&chrome_visual, false, None)?;
            root_visual.AddVisual(&viewport_visual, true, Some(&chrome_visual))?;
            for slot in &line_slots {
                viewport_visual.AddVisual(&slot.visual, false, None)?;
            }
        }

        Ok(Self {
            root_visual,
            root_effect,
            chrome_visual,
            chrome_surface: None,
            chrome_w: 0,
            chrome_h: 0,
            chrome_cache_hash: 0,
            viewport_visual,
            line_slots,
            visible: false,
            last_state_hash: u64::MAX,
            last_active_index: None,
            last_active_change: Instant::now() - std::time::Duration::from_secs(5),
        })
    }

    fn invalidate(&mut self) {
        self.chrome_cache_hash = 0;
        self.last_state_hash = u64::MAX;
        for slot in &mut self.line_slots {
            slot.cache_key = None;
            slot.has_state = false;
        }
    }

    fn hide_all(&mut self) -> Result<bool> {
        if !self.visible {
            return Ok(false);
        }
        unsafe {
            self.root_effect.SetOpacity2(0.0)?;
            self.chrome_visual.SetContent(None)?;
        }
        for slot in &mut self.line_slots {
            let _ = slot.hide();
        }
        self.visible = false;
        self.chrome_cache_hash = 0;
        self.last_state_hash = u64::MAX;
        self.last_active_index = None;
        Ok(true)
    }
}

#[cfg(test)]
fn overhead_surface_size(w: f32, h: f32, pad: f32) -> (u32, u32) {
    let aligned = |size: f32| ((size + pad * 2.0).ceil() as u32 + 63) & !63;
    (
        aligned(w).clamp(64, MAX_OVERHEAD_SURFACE_W),
        aligned(h).clamp(64, MAX_OVERHEAD_SURFACE_H),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OverheadCacheKey {
    outline: bool,
    style: u8,
    bg_opacity_bits: u32,
    tail_offset_q: i32,
    anchor_dy_q: i32,
    entity_id: u32,
    text_hash: u64,
    font_px: u32,
    hud_scale_bits: u32,
    white_scale_bits: u32,
}

struct OverheadVisualSlot {
    visual: IDCompositionVisual,
    effect_group: IDCompositionEffectGroup,
    scale_transform: IDCompositionScaleTransform,
    surface: Option<IDCompositionSurface>,
    surface_w: u32,
    surface_h: u32,
    entity_id: Option<u32>,
    cached_layout: Option<(OverheadCacheKey, OverheadLayout)>,
    visible: bool,
    has_pos: bool,
    last_x: f32,
    last_y: f32,
    last_alpha: f32,
    // Smooth GPU scale state (filtered inside OverheadAnimator)
    has_scale: bool,
    scale_end: f32,
}

impl OverheadVisualSlot {
    fn new(dcomp: &IDCompositionDesktopDevice) -> Result<Self> {
        let visual: IDCompositionVisual = unsafe { dcomp.CreateVisual() }
            .context("CreateVisual(overhead) failed")?
            .cast()?;
        let effect_group =
            unsafe { dcomp.CreateEffectGroup() }.context("CreateEffectGroup(overhead) failed")?;
        let scale_transform = unsafe { dcomp.CreateScaleTransform() }
            .context("CreateScaleTransform(overhead) failed")?;
        unsafe {
            effect_group.SetOpacity2(0.0)?;
            visual.SetEffect(&effect_group)?;
            visual.SetTransform(&scale_transform)?;
        }
        Ok(Self {
            visual,
            effect_group,
            scale_transform,
            surface: None,
            surface_w: 0,
            surface_h: 0,
            entity_id: None,
            cached_layout: None,
            visible: false,
            has_pos: false,
            last_x: 0.0,
            last_y: 0.0,
            last_alpha: 0.0,
            has_scale: false,
            scale_end: 1.0,
        })
    }

    fn hide(&mut self) -> Result<bool> {
        if !self.visible {
            return Ok(false);
        }
        unsafe {
            self.effect_group.SetOpacity2(0.0)?;
            self.visual.SetContent(None)?;
        }
        self.visible = false;
        self.entity_id = None;
        self.cached_layout = None;
        self.has_pos = false;
        self.last_alpha = 0.0;
        self.has_scale = false;
        Ok(true)
    }
}

pub struct DCompRenderer {
    d3d_device: ID3D11Device,
    dxgi_factory: IDXGIFactory2,
    _d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    dcomp_device: IDCompositionDesktopDevice,
    dcomp_target: IDCompositionTarget,
    root_visual: IDCompositionVisual,
    hud_visual: IDCompositionVisual,
    hud_surface: IDCompositionVirtualSurface,
    hud_has_content: bool,
    hud_in_front: bool,
    lyrics_tree: LyricsVisualTree,
    overhead_slots: [OverheadVisualSlot; MAX_OVERHEAD_SLOTS],
    visual_attached: bool,
    text_engine: TextEngine,
    overhead_anim: OverheadAnimator,
    display_info: DisplayColorInfo,
    os_sdr_white_nits: f32,
    width: u32,
    height: u32,
    force_sdr: bool,
    single_swapchain: bool,
    device_mode: RenderDeviceMode,
}

impl DCompRenderer {
    pub fn new(hwnd: HWND, rect: RECT, cfg: &LeonidaConfig, force_sdr: bool) -> Result<Self> {
        Self::new_with_mode(hwnd, rect, cfg, force_sdr, false)
    }

    pub fn new_with_mode(
        hwnd: HWND,
        rect: RECT,
        cfg: &LeonidaConfig,
        force_sdr: bool,
        single_swapchain: bool,
    ) -> Result<Self> {
        let width = (rect.right - rect.left).max(1) as u32;
        let height = (rect.bottom - rect.top).max(1) as u32;
        let device_mode = cfg.render.device;

        // 1. D3D11 device: CPU WARP by default (isolates overlay from GPU driver resets on Alt-Tab).
        let mut d3d_device: Option<ID3D11Device> = None;
        if device_mode == RenderDeviceMode::Hardware {
            if let Some(adapter) = select_adapter_for_rect(rect) {
                if let Ok(base_adapter) = adapter.cast::<IDXGIAdapter>() {
                    let _ = unsafe {
                        D3D11CreateDevice(
                            Some(&base_adapter),
                            D3D_DRIVER_TYPE_UNKNOWN,
                            None,
                            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                            None,
                            D3D11_SDK_VERSION,
                            Some(&mut d3d_device),
                            None,
                            None,
                        )
                    };
                }
            }
            if d3d_device.is_none() {
                let _ = unsafe {
                    D3D11CreateDevice(
                        None,
                        D3D_DRIVER_TYPE_HARDWARE,
                        None,
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut d3d_device),
                        None,
                        None,
                    )
                };
            }
        }
        if d3d_device.is_none() {
            unsafe {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    None,
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut d3d_device),
                    None,
                    None,
                )
            }
            .context("D3D11CreateDevice(WARP) failed")?;
        }
        let d3d_device = d3d_device.context("D3D11 device was null")?;
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;
        let dxgi_factory: IDXGIFactory2 =
            unsafe { CreateDXGIFactory1() }.context("CreateDXGIFactory1 failed")?;

        // 2. Detect HDR10 / SDR and Windows SDR white level.
        let use_mpo_bgra8 = force_sdr
            || matches!(
                cfg.render.hdr_white_level,
                leonida_core::config::HdrWhiteLevelMode::Auto
            );
        let (mut display_info, os_sdr_white_nits) = detect_display_color_info(
            &dxgi_factory,
            rect,
            cfg.render.hdr_white_level,
            use_mpo_bgra8,
        );

        // 3. Direct2D 1.1 factory and device (no persistent device context; surfaces yield one on BeginDraw)
        let d2d_factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .context("D2D1CreateFactory failed")?;
        let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device) }
            .context("ID2D1Factory1::CreateDevice failed")?;

        // 4. Swapchain-free DirectComposition desktop device + sparse virtual HUD surface
        let dcomp_device: IDCompositionDesktopDevice =
            unsafe { DCompositionCreateDevice2(&d2d_device) }
                .context("DCompositionCreateDevice2 failed")?;
        let dcomp_target = unsafe { dcomp_device.CreateTargetForHwnd(hwnd, true) }
            .context("CreateTargetForHwnd failed")?;
        let root_visual: IDCompositionVisual = unsafe { dcomp_device.CreateVisual() }
            .context("CreateVisual(root) failed")?
            .cast()?;
        let hud_visual: IDCompositionVisual = unsafe { dcomp_device.CreateVisual() }
            .context("CreateVisual(hud) failed")?
            .cast()?;

        let hud_surface = match unsafe {
            dcomp_device.CreateVirtualSurface(
                width,
                height,
                display_info.swapchain_format,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )
        } {
            Ok(surface) => surface,
            Err(_) if display_info.swapchain_format != DXGI_FORMAT_B8G8R8A8_UNORM => {
                display_info = DisplayColorInfo::sdr();
                unsafe {
                    dcomp_device.CreateVirtualSurface(
                        width,
                        height,
                        DXGI_FORMAT_B8G8R8A8_UNORM,
                        DXGI_ALPHA_MODE_PREMULTIPLIED,
                    )
                }
                .context("CreateVirtualSurface(BGRA8 fallback) failed")?
            }
            Err(e) => return Err(e).context("CreateVirtualSurface failed"),
        };

        let lyrics_tree = LyricsVisualTree::new(&dcomp_device)?;

        let overhead_slots = [
            OverheadVisualSlot::new(&dcomp_device)?,
            OverheadVisualSlot::new(&dcomp_device)?,
            OverheadVisualSlot::new(&dcomp_device)?,
            OverheadVisualSlot::new(&dcomp_device)?,
        ];

        unsafe {
            root_visual.AddVisual(&hud_visual, false, None)?;
            root_visual.AddVisual(&lyrics_tree.root_visual, true, Some(&hud_visual))?;
            for slot in &overhead_slots {
                root_visual.AddVisual(&slot.visual, true, Some(&lyrics_tree.root_visual))?;
            }
            dcomp_target.SetRoot(&root_visual)?;
            dcomp_device.Commit()?;
        }

        // 5. DirectWrite text engine (with optional runtime custom font)
        let text_engine = TextEngine::new(
            cfg.render.native_font_path.as_deref(),
            cfg.render.native_font_family.as_deref(),
            cfg.render.ui_font_family.as_deref(),
        )?;

        Ok(Self {
            d3d_device,
            dxgi_factory,
            _d2d_factory: d2d_factory,
            _d2d_device: d2d_device,
            dcomp_device,
            dcomp_target,
            root_visual,
            hud_visual,
            hud_surface,
            hud_has_content: false,
            hud_in_front: false,
            lyrics_tree,
            overhead_slots,
            visual_attached: true,
            text_engine,
            overhead_anim: OverheadAnimator::default(),
            display_info,
            os_sdr_white_nits,
            width,
            height,
            force_sdr,
            single_swapchain,
            device_mode,
        })
    }

    pub fn is_single_swapchain(&self) -> bool {
        self.single_swapchain
    }

    pub fn display_info(&self) -> DisplayColorInfo {
        self.display_info
    }

    pub fn os_sdr_white_nits(&self) -> f32 {
        self.os_sdr_white_nits
    }

    pub fn native_font_family(&self) -> &str {
        self.text_engine.native_family()
    }

    pub fn ui_font_family(&self) -> &str {
        self.text_engine.ui_family()
    }

    pub fn display_refresh_hz(&self, rect: RECT) -> u32 {
        query_display_refresh_hz(rect)
    }

    /// Detach the DComp root visual and trim virtual surface backing memory on hide / Alt-Tab.
    pub fn suspend_for_hide(&mut self) -> Result<()> {
        if !self.visual_attached {
            return Ok(());
        }
        self.lyrics_tree.hide_all()?;
        for slot in &mut self.overhead_slots {
            slot.hide()?;
        }
        self.overhead_anim = OverheadAnimator::default();
        unsafe {
            self.dcomp_target.SetRoot(None)?;
            let _ = self.hud_visual.SetContent(None);
            let _ = self.hud_surface.Trim(None);
            self.dcomp_device.Commit()?;
        }
        self.hud_has_content = false;
        self.visual_attached = false;
        Ok(())
    }

    /// Ensure the DComp root visual is attached before rendering a visible frame.
    pub fn ensure_visual_attached(&mut self) -> Result<()> {
        if self.visual_attached {
            return Ok(());
        }
        unsafe {
            self.dcomp_target.SetRoot(&self.root_visual)?;
            self.dcomp_device.Commit()?;
        }
        self.visual_attached = true;
        Ok(())
    }

    pub fn set_visual_attached(&mut self, attached: bool) -> Result<()> {
        if attached {
            self.ensure_visual_attached()
        } else {
            self.suspend_for_hide()
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.width && height == self.height {
            return Ok(());
        }
        unsafe {
            self.hud_surface
                .Resize(width, height)
                .context("IDCompositionVirtualSurface::Resize failed")?;
            let _ = self.hud_surface.Trim(None);
        }
        self.width = width;
        self.height = height;
        self.lyrics_tree.invalidate();
        for slot in &mut self.overhead_slots {
            slot.cached_layout = None;
            slot.has_pos = false;
            slot.has_scale = false;
        }
        unsafe {
            self.dcomp_device.Commit()?;
        }
        Ok(())
    }

    /// Refresh white level from updated config without recreating surfaces.
    pub fn sync_config(&mut self, cfg: &LeonidaConfig) {
        self.text_engine.outline = cfg.render.outline;
        self.display_info = self
            .display_info
            .with_white_mode(cfg.render.hdr_white_level, self.os_sdr_white_nits);
    }

    pub(crate) fn device_lost(err: &anyhow::Error) -> bool {
        err.chain().any(|cause| {
            cause
                .downcast_ref::<windows::core::Error>()
                .is_some_and(|e| {
                    matches!(
                        e.code(),
                        DXGI_ERROR_DEVICE_REMOVED
                            | DXGI_ERROR_DEVICE_RESET
                            | DXGI_ERROR_DEVICE_HUNG
                            | DXGI_ERROR_DRIVER_INTERNAL_ERROR
                            | D2DERR_RECREATE_TARGET
                    )
                })
        })
    }

    /// Returns false when the device or surface format must be recreated.
    pub fn refresh_display_info(&mut self, rect: RECT, cfg: &LeonidaConfig) -> bool {
        unsafe {
            let dcomp1_ok = self
                .dcomp_device
                .cast::<IDCompositionDevice>()
                .is_ok_and(|d| d.CheckDeviceState().is_ok_and(|v| v.as_bool()));
            if self.d3d_device.GetDeviceRemovedReason().is_err() || !dcomp1_ok {
                return false;
            }
            if !self.dxgi_factory.IsCurrent().as_bool() {
                if self.device_mode == RenderDeviceMode::Warp {
                    let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory2>() else {
                        return false;
                    };
                    self.dxgi_factory = factory;
                } else {
                    return false;
                }
            }
        }
        let use_mpo_bgra8 = self.force_sdr
            || matches!(
                cfg.render.hdr_white_level,
                leonida_core::config::HdrWhiteLevelMode::Auto
            );
        let (info, os_nits) = detect_display_color_info(
            &self.dxgi_factory,
            rect,
            cfg.render.hdr_white_level,
            use_mpo_bgra8,
        );
        if info.swapchain_format != self.display_info.swapchain_format
            && self.device_mode != RenderDeviceMode::Warp
        {
            return false;
        }
        self.os_sdr_white_nits = os_nits;
        self.display_info = info.with_white_mode(cfg.render.hdr_white_level, os_nits);
        true
    }

    /// Continuous 15 Hz pulse is disabled so idle HUD frames never redraw.
    pub fn has_active_hud_animations(&self, _snapshot: &HudSnapshot, _cfg: &LeonidaConfig) -> bool {
        false
    }

    /// Explicitly hide and clear all lyrics visuals (e.g. on Alt-Tab/unfocus or radio off).
    pub fn clear_lyrics(&mut self) {
        if let Ok(true) = self.lyrics_tree.hide_all() {
            unsafe {
                let _ = self.dcomp_device.Commit();
            }
        }
    }

    /// Returns true if the independent DComp lyrics subtree should be visible or needs hiding.
    pub fn has_active_lyrics(&self, snapshot: &HudSnapshot, cfg: &LeonidaConfig) -> bool {
        self.lyrics_tree.visible
            || (snapshot.visible && panel_visible(&snapshot.lyrics, &cfg.music, cfg.render.opacity))
    }

    /// Returns true if any overhead NPC caption is active or currently fading out.
    pub fn has_active_overhead(&self, snapshot: &HudSnapshot, cfg: &LeonidaConfig) -> bool {
        if !snapshot.visible {
            return self.overhead_slots.iter().any(|s| s.visible)
                || (self.single_swapchain && self.overhead_anim.has_any());
        }
        if cfg.npc.display == ChannelDisplayMode::Off || cfg.render.opacity <= 0.01 {
            return self.overhead_slots.iter().any(|s| s.visible)
                || (self.single_swapchain && self.overhead_anim.has_any());
        }
        !snapshot.overhead_captions.is_empty()
            || self.overhead_anim.has_any()
            || self.overhead_slots.iter().any(|s| s.visible)
    }

    /// Returns true if overhead captions currently have active fade or motion interpolation.
    pub fn is_overhead_animating(&self) -> bool {
        self.overhead_anim.is_animating()
    }

    /// Returns true if any visual module (main HUD or overhead slots) has an active animation.
    pub fn has_active_animations(&self, snapshot: &HudSnapshot, cfg: &LeonidaConfig) -> bool {
        self.has_active_hud_animations(snapshot, cfg)
            || (snapshot.visible && self.overhead_anim.is_animating())
    }

    /// Update only the independent 144 Hz GPU-interpolated NPC overhead visual slots
    /// without touching or presenting the 4K main HUD swapchain.
    pub fn update_overhead_only(
        &mut self,
        snapshot: &HudSnapshot,
        cfg: &LeonidaConfig,
        dt_sec: f32,
        is_new_sample: bool,
    ) -> Result<bool> {
        if self.single_swapchain {
            return Ok(false);
        }
        self.sync_config(cfg);

        let global_opacity = cfg.render.opacity.clamp(0.0, 1.0);
        let incoming = if snapshot.visible
            && global_opacity > 0.01
            && cfg.npc.display != ChannelDisplayMode::Off
        {
            snapshot.overhead_captions.as_slice()
        } else {
            &[]
        };

        self.overhead_anim.step_at_sample(
            incoming,
            &cfg.npc,
            dt_sec,
            Instant::now(),
            is_new_sample,
        );
        if !self.overhead_anim.has_any() && !self.overhead_slots.iter().any(|s| s.visible) {
            return Ok(false);
        }
        if self.overhead_anim.has_any() {
            self.ensure_visual_attached()?;
        }

        let w = self.width as f32;
        let h = self.height as f32;
        let ui_scale = cfg.render.ui_scale.clamp(0.5, 2.5);
        let hud_scale = (w / 1920.0).min(h / 1080.0) * ui_scale;
        let style = cfg.npc.style;
        let bg_opacity = cfg.npc.background_opacity.clamp(0.0, 1.0);
        let base_pad_px = match style {
            NpcCaptionStyle::Mist | NpcCaptionStyle::BottomStrip => {
                (34.0 * hud_scale).ceil().max(24.0)
            }
            _ => (24.0 * hud_scale).ceil().max(16.0),
        };
        let max_box_w = (OVERHEAD_MAX_BOX_W_1080P * hud_scale)
            .min(w * 0.38)
            .min(MAX_OVERHEAD_SURFACE_W as f32 - 2.0 * base_pad_px);

        let resolved = self.overhead_anim.resolved_captions();
        let limit = cfg.npc.max_simultaneous.clamp(1, MAX_OVERHEAD_SLOTS);

        struct PreparedSlot {
            entity_id: u32,
            anchor_x: f32,
            anchor_y: f32,
            alpha: f32,
            target_scale: f32,
            layout: OverheadLayout,
            cache_key: OverheadCacheKey,
        }

        let mut prepared: Vec<PreparedSlot> = Vec::with_capacity(limit);
        let mut box_inputs: Vec<OverheadBoxInput> = Vec::with_capacity(limit);
        let mut ref_font_px =
            compute_overhead_font_px(w, h, ui_scale, snapshot.native_subtitle_size, &cfg.npc, 1.0);

        for cap in &resolved {
            if prepared.len() >= limit {
                break;
            }
            let alpha = (cap.alpha * global_opacity).clamp(0.0, 1.0);
            if alpha <= 0.01 {
                continue;
            }
            let (primary_str, secondary_str) = select_overhead_lines(&cap.source, cfg.npc.display);
            if primary_str.is_empty() {
                continue;
            }

            // Rasterize once at crisp 1.0x reference size; distance scaling is driven smoothly
            // at display refresh on the GPU via IDCompositionScaleTransform (zero surface rebuilds!).
            let base_font_px = compute_overhead_font_px(
                w,
                h,
                ui_scale,
                snapshot.native_subtitle_size,
                &cfg.npc,
                1.0,
            );
            ref_font_px = base_font_px;
            let target_scale = cap.distance_scale.clamp(0.60, MAX_DISTANCE_SCALE);
            let mut hasher = DefaultHasher::new();
            primary_str.hash(&mut hasher);
            secondary_str.hash(&mut hasher);
            let cache_key = OverheadCacheKey {
                outline: cfg.render.outline,
                style: style as u8,
                bg_opacity_bits: bg_opacity.to_bits(),
                tail_offset_q: 0,
                anchor_dy_q: 0,
                entity_id: cap.entity_id,
                text_hash: hasher.finish(),
                font_px: base_font_px.round().max(12.0) as u32,
                hud_scale_bits: hud_scale.to_bits(),
                white_scale_bits: self.display_info.white_scale.to_bits(),
            };
            let cached = self
                .overhead_slots
                .iter()
                .filter_map(|s| s.cached_layout.as_ref())
                .find(|(key, _)| {
                    key.entity_id == cache_key.entity_id
                        && key.text_hash == cache_key.text_hash
                        && key.font_px == cache_key.font_px
                        && key.hud_scale_bits == cache_key.hud_scale_bits
                        && key.white_scale_bits == cache_key.white_scale_bits
                        && key.outline == cache_key.outline
                });
            let layout = match cached {
                Some((_, layout)) => layout.clone(),
                None => OverheadLayout::new(
                    &self.text_engine,
                    (primary_str, secondary_str),
                    cache_key.font_px as f32,
                    max_box_w,
                    h,
                    hud_scale,
                    MAX_DISTANCE_SCALE,
                )?,
            };

            let (_, _, anchor_gap) = overhead_backdrop_metrics(layout.font_px, style);
            let box_w = layout.width;
            let box_h = layout.height + anchor_gap;

            // Feed scaled footprint into the 2D overlap solver
            box_inputs.push(OverheadBoxInput {
                entity_id: cap.entity_id,
                anchor_x: cap.screen_x * w,
                anchor_y: cap.screen_y * h,
                width: box_w * target_scale,
                height: box_h * target_scale,
                distance_m: cap.distance_m,
            });

            prepared.push(PreparedSlot {
                entity_id: cap.entity_id,
                anchor_x: cap.screen_x * w,
                anchor_y: cap.screen_y * h,
                alpha,
                target_scale,
                layout,
                cache_key,
            });
        }

        let gap = overhead_layout_gap(ref_font_px, hud_scale, style);
        let placed = solve_overhead_layout_ex(&box_inputs, w, h, gap);
        let safe_margin_x = w * 0.03;
        let safe_top = h * 0.04;
        let safe_bottom = h * 0.78;

        // Assign stable slots by entity_id so multiple speakers never swap visuals/surfaces on distance ties
        let mut slot_assignment: [Option<usize>; MAX_OVERHEAD_SLOTS] = [None; MAX_OVERHEAD_SLOTS];
        let mut assigned_placed = vec![false; placed.len()];

        // Pass 1: keep existing entity_id in its current slot
        for (p_idx, p_box) in placed.iter().enumerate() {
            if let Some(s_idx) = self
                .overhead_slots
                .iter()
                .position(|s| s.entity_id == Some(p_box.entity_id))
            {
                if slot_assignment[s_idx].is_none() {
                    slot_assignment[s_idx] = Some(p_idx);
                    assigned_placed[p_idx] = true;
                }
            }
        }
        // Pass 2: assign remaining new entities to free slots
        for (p_idx, was_assigned) in assigned_placed.iter().enumerate() {
            if *was_assigned {
                continue;
            }
            if let Some(s_idx) = slot_assignment.iter().position(|a| a.is_none()) {
                slot_assignment[s_idx] = Some(p_idx);
            }
        }

        let mut any_changed = false;

        for (slot_idx, slot) in self.overhead_slots.iter_mut().enumerate() {
            let Some(p_idx) = slot_assignment[slot_idx] else {
                if slot.hide()? {
                    any_changed = true;
                }
                continue;
            };
            let p_box = &placed[p_idx];
            let Some(item) = prepared.iter().find(|p| p.entity_id == p_box.entity_id) else {
                if slot.hide()? {
                    any_changed = true;
                }
                continue;
            };

            // Smoothly glide only the solver displacement so camera pans stay tight while nudges never snap.
            let max_x = (w - safe_margin_x - p_box.rect.w).max(safe_margin_x);
            let ideal_x = (item.anchor_x - p_box.rect.w * 0.5).clamp(safe_margin_x, max_x);
            let bottom = (safe_bottom - p_box.rect.h).max(safe_top);
            let ideal_y = (item.anchor_y - p_box.rect.h).clamp(safe_top, bottom);
            let (smooth_off_x, smooth_off_y) = self.overhead_anim.smooth_layout_offset(
                item.entity_id,
                p_box.rect.x - ideal_x,
                p_box.rect.y - ideal_y,
                dt_sec,
            );
            let draw_rect_x = ideal_x + smooth_off_x;
            let draw_rect_y = ideal_y + smooth_off_y;

            let (style_pad_x, style_pad_y, anchor_gap) =
                overhead_backdrop_metrics(item.layout.font_px, style);
            let (mist_pad_x, mist_pad_y) = if style == NpcCaptionStyle::Mist {
                let (rx, ry) =
                    mist_radii(item.layout.width, item.layout.height, item.layout.font_px);
                (
                    (rx - item.layout.width * 0.5 + 4.0).max(0.0),
                    (ry - item.layout.height * 0.5 + 4.0).max(0.0),
                )
            } else {
                (0.0, 0.0)
            };
            let pad_x = style_pad_x.max(mist_pad_x).max(base_pad_px);
            let pad_y = style_pad_y.max(mist_pad_y).max(base_pad_px * 0.85);
            let dot_pad = (item.layout.font_px * 0.14).clamp(2.4, 5.4) + 5.0;

            let inv_scale = 1.0 / item.target_scale.max(0.5);
            let raw_anchor_dx = (item.anchor_x - (draw_rect_x + p_box.rect.w * 0.5)) * inv_scale;
            let raw_anchor_dy = (item.anchor_y - (draw_rect_y + p_box.rect.h)) * inv_scale;

            // Clamp tether reach so the cached surface stays bounded inside MAX_OVERHEAD_SURFACE_W/H.
            let max_tether_x = ((MAX_OVERHEAD_SURFACE_W as f32 - item.layout.width) * 0.5
                - dot_pad)
                .max(0.0)
                .min(260.0 * hud_scale);
            let max_tether_y =
                (MAX_OVERHEAD_SURFACE_H as f32 - item.layout.height - anchor_gap - pad_y - dot_pad)
                    .max(0.0)
                    .min(240.0 * hud_scale);
            let clamped_dx = raw_anchor_dx.clamp(-max_tether_x, max_tether_x);
            let clamped_dy = raw_anchor_dy.clamp(-140.0 * hud_scale, max_tether_y);

            let mut key = item.cache_key;
            // Quantize anchor offsets to 8px steps so subtle sway never re-rasterizes the surface.
            key.tail_offset_q = (clamped_dx / 8.0).round() as i32;
            key.anchor_dy_q = (clamped_dy / 8.0).round() as i32;
            let q_anchor_dx = key.tail_offset_q as f32 * 8.0;
            let q_anchor_dy = key.anchor_dy_q as f32 * 8.0;

            let pad_left = pad_x.max(-q_anchor_dx - item.layout.width * 0.5 + dot_pad);
            let pad_right = pad_x.max(q_anchor_dx - item.layout.width * 0.5 + dot_pad);
            let pad_top = pad_y.max(-q_anchor_dy - item.layout.height - anchor_gap + dot_pad);
            let pad_bottom = pad_y.max(anchor_gap + q_anchor_dy + dot_pad);

            let align64 = |v: f32| (v.ceil() as u32 + 63) & !63;
            let req_w =
                align64(pad_left + item.layout.width + pad_right).clamp(64, MAX_OVERHEAD_SURFACE_W);
            let req_h = align64(pad_top + item.layout.height + anchor_gap + pad_bottom)
                .clamp(64, MAX_OVERHEAD_SURFACE_H);

            let needs_redraw = slot.cached_layout.as_ref().map(|(k, _)| *k) != Some(key)
                || slot.surface.is_none()
                || slot.surface_w < req_w
                || slot.surface_h < req_h;

            if needs_redraw {
                let need_new_surface =
                    slot.surface.is_none() || slot.surface_w < req_w || slot.surface_h < req_h;
                if need_new_surface {
                    let alloc_w = req_w.max(slot.surface_w);
                    let alloc_h = req_h.max(slot.surface_h);
                    let surface = unsafe {
                        self.dcomp_device.CreateSurface(
                            alloc_w,
                            alloc_h,
                            self.display_info.swapchain_format,
                            DXGI_ALPHA_MODE_PREMULTIPLIED,
                        )
                    }
                    .context("DComposition::CreateSurface(overhead) failed")?;
                    unsafe {
                        slot.visual.SetContent(&surface)?;
                    }
                    slot.surface = Some(surface);
                    slot.surface_w = alloc_w;
                    slot.surface_h = alloc_h;
                } else if !slot.visible {
                    if let Some(ref surface) = slot.surface {
                        unsafe {
                            slot.visual.SetContent(surface)?;
                        }
                    }
                }

                if let Some(ref surface) = slot.surface {
                    let text_center_x = pad_left + item.layout.width * 0.5;
                    let draw_x = text_center_x - max_box_w * 0.5;
                    let draw_y = pad_top;
                    draw_on_surface(surface, slot.surface_w, slot.surface_h, |ctx| {
                        draw_overhead_styled(
                            ctx,
                            &self.text_engine,
                            &self.display_info,
                            &item.layout,
                            draw_x,
                            draw_y,
                            max_box_w,
                            style,
                            bg_opacity,
                            q_anchor_dx,
                            q_anchor_dy,
                            1.0,
                            true,
                            item.entity_id,
                        )
                    })?;
                }
                slot.cached_layout = Some((key, item.layout.clone()));
            } else if !slot.visible {
                if let Some(ref surface) = slot.surface {
                    unsafe {
                        slot.visual.SetContent(surface)?;
                    }
                }
            }

            // Scale pivot at bottom-center anchor so text stays rock-steady even as tether extends.
            let center_x = pad_left + item.layout.width * 0.5;
            let center_y = pad_top + item.layout.height + anchor_gap;
            let target_x = (draw_rect_x + p_box.rect.w * 0.5) - center_x;
            let target_y = (draw_rect_y + p_box.rect.h) - center_y;

            let is_new_entity = !slot.has_pos || slot.entity_id != Some(item.entity_id);
            let pos_changed = is_new_entity
                || (target_x - slot.last_x).abs() >= OVERHEAD_POS_EPSILON
                || (target_y - slot.last_y).abs() >= OVERHEAD_POS_EPSILON;
            let alpha_changed = !slot.visible
                || is_new_entity
                || (item.alpha - slot.last_alpha).abs() >= OVERHEAD_ALPHA_EPSILON;
            let scale_changed = is_new_entity
                || !slot.has_scale
                || (item.target_scale - slot.scale_end).abs() >= OVERHEAD_SCALE_EPSILON;

            if needs_redraw || !slot.visible || pos_changed || alpha_changed || scale_changed {
                if needs_redraw || is_new_entity || !slot.has_scale {
                    unsafe {
                        slot.scale_transform.SetCenterX2(center_x)?;
                        slot.scale_transform.SetCenterY2(center_y)?;
                    }
                }
                if scale_changed {
                    // Direct smooth float update (filtered inside OverheadAnimator); avoids per-tick
                    // IDCompositionAnimation restarts and C1 velocity kinks.
                    unsafe {
                        slot.scale_transform.SetScaleX2(item.target_scale)?;
                        slot.scale_transform.SetScaleY2(item.target_scale)?;
                        slot.visual.SetTransform(&slot.scale_transform)?;
                    }
                    slot.scale_end = item.target_scale;
                    slot.has_scale = true;
                }

                if pos_changed {
                    unsafe {
                        slot.visual.SetOffsetX2(target_x)?;
                        slot.visual.SetOffsetY2(target_y)?;
                    }
                    slot.last_x = target_x;
                    slot.last_y = target_y;
                    slot.has_pos = true;
                }

                if alpha_changed {
                    unsafe {
                        slot.effect_group.SetOpacity2(item.alpha)?;
                        slot.visual.SetEffect(&slot.effect_group)?;
                    }
                    slot.last_alpha = item.alpha;
                }

                slot.entity_id = Some(item.entity_id);
                slot.visible = true;
                any_changed = true;
            }
        }

        if any_changed {
            unsafe {
                self.dcomp_device.Commit()?;
            }
        }
        Ok(any_changed)
    }

    /// Update only the independent 120/144/240 Hz GPU-scrolled lyrics visual subtree
    /// without touching or presenting the 4K main HUD swapchain.
    /// Zero CPU/GPU work when lyrics state has not changed.
    pub fn update_lyrics_only(
        &mut self,
        snapshot: &HudSnapshot,
        cfg: &LeonidaConfig,
    ) -> Result<bool> {
        if self.single_swapchain {
            return Ok(false);
        }
        self.sync_config(cfg);
        let global_opacity = cfg.render.opacity.clamp(0.0, 1.0);
        let panel_alpha = (snapshot.lyrics.alpha * global_opacity).clamp(0.0, 1.0);
        let window = LyricsWindow::new(
            &snapshot.lyrics,
            cfg.music.max_visible_lines.min(MAX_LYRICS_LINE_SLOTS),
        );
        let header = header_visible(&snapshot.lyrics, &cfg.music);
        let active_visible = snapshot.visible
            && panel_visible(&snapshot.lyrics, &cfg.music, global_opacity)
            && (header || !window.lines.is_empty());

        if !active_visible {
            if self.lyrics_tree.hide_all()? {
                unsafe {
                    self.dcomp_device.Commit()?;
                }
                return Ok(true);
            }
            return Ok(false);
        }
        self.ensure_visual_attached()?;

        let LyricsHashes {
            track: track_hash,
            chrome: chrome_hash,
            state: state_hash,
        } = LyricsHashes::new(
            &snapshot.lyrics,
            &window,
            cfg,
            (self.width, self.height),
            self.display_info.white_scale,
            panel_alpha,
        );

        if self.lyrics_tree.visible && state_hash == self.lyrics_tree.last_state_hash {
            return Ok(false);
        }

        let now = Instant::now();
        let active_changed = self.lyrics_tree.last_active_index != window.active;
        let (scroll_dur, op_dur) = if active_changed {
            let since_prev = now
                .saturating_duration_since(self.lyrics_tree.last_active_change)
                .as_secs_f64();
            self.lyrics_tree.last_active_change = now;
            self.lyrics_tree.last_active_index = window.active;
            if since_prev < 0.9 {
                (LYRICS_FAST_SCROLL_DURATION_SEC, 0.24)
            } else {
                (LYRICS_SCROLL_DURATION_SEC, LYRICS_OPACITY_DURATION_SEC)
            }
        } else {
            (LYRICS_SCROLL_DURATION_SEC, LYRICS_OPACITY_DURATION_SEC)
        };

        let w = self.width as f32;
        let h = self.height as f32;
        let LyricsViewport {
            hud_scale,
            pad_x,
            pad_y,
            panel_x,
            panel_w,
            lyrics_y,
            lyrics_h,
            veil_left,
            veil_top,
            veil_bottom,
        } = LyricsViewport::new(
            w,
            h,
            cfg.render.ui_scale,
            &cfg.music,
            header,
            !window.lines.is_empty(),
        );

        // 1. Update chrome surface (soft right-anchored veil + song title/artist/divider) only when track/size changes
        let chrome_w = ((w - veil_left).ceil() as u32).clamp(1, 2048);
        let chrome_h = ((veil_bottom - veil_top).ceil() as u32).clamp(1, 2048);

        if self.lyrics_tree.chrome_cache_hash != chrome_hash
            || self.lyrics_tree.chrome_surface.is_none()
            || self.lyrics_tree.chrome_w != chrome_w
            || self.lyrics_tree.chrome_h != chrome_h
        {
            let surface = unsafe {
                self.dcomp_device.CreateSurface(
                    chrome_w,
                    chrome_h,
                    self.display_info.swapchain_format,
                    DXGI_ALPHA_MODE_PREMULTIPLIED,
                )
            }
            .context("DComposition::CreateSurface(lyrics_chrome) failed")?;

            draw_on_surface(&surface, chrome_w, chrome_h, |ctx| {
                let _ = draw_contrast_veil(
                    ctx,
                    &self.display_info,
                    D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: chrome_w as f32,
                        bottom: chrome_h as f32,
                    },
                    1.0,
                );
                if header {
                    let local_panel_x = panel_x - veil_left;
                    let local_header_bottom = (lyrics_y - veil_top) - 10.0 * hud_scale;
                    let _ = draw_lyrics_header(
                        ctx,
                        &self.text_engine,
                        &self.display_info,
                        &snapshot.lyrics.track_title,
                        &snapshot.lyrics.artist,
                        local_panel_x,
                        local_header_bottom,
                        panel_w,
                        hud_scale,
                        1.0,
                    );
                }
                Ok(())
            })?;
            unsafe {
                self.lyrics_tree.chrome_visual.SetContent(&surface)?;
                self.lyrics_tree.chrome_visual.SetOffsetX2(veil_left)?;
                self.lyrics_tree.chrome_visual.SetOffsetY2(veil_top)?;
            }
            self.lyrics_tree.chrome_surface = Some(surface);
            self.lyrics_tree.chrome_w = chrome_w;
            self.lyrics_tree.chrome_h = chrome_h;
            self.lyrics_tree.chrome_cache_hash = chrome_hash;
        }

        // 2. Position and hardware-clip the lyrics viewport visual
        unsafe {
            self.lyrics_tree
                .viewport_visual
                .SetOffsetX2(panel_x - pad_x)?;
            self.lyrics_tree.viewport_visual.SetOffsetY2(lyrics_y)?;
            self.lyrics_tree.viewport_visual.SetClip2(&D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: panel_w + pad_x * 2.0,
                bottom: lyrics_h,
            })?;
            self.lyrics_tree.root_effect.SetOpacity2(panel_alpha)?;
        }

        // 3. Measure visible window lines at real draw fonts and solve zero-overlap cumulative layout
        let english_font_px = 25.0 * hud_scale;
        let text_w = (panel_w - 8.0 * hud_scale).max(1.0);

        struct PreparedLyric {
            is_active: bool,
            primary_layout: windows::Win32::Graphics::DirectWrite::IDWriteTextLayout,
            total_h: f32,
            cache_key: LyricsLineCacheKey,
        }

        let mut prepared = Vec::with_capacity(window.lines.len());
        let mut measure_inputs = Vec::with_capacity(window.lines.len());

        for line in window.lines {
            let is_active = window.active == Some(line.index);
            let (primary_str, _) = select_lyric_lines(&line.source, cfg.music.display);
            if primary_str.is_empty() {
                continue;
            }

            let mut th = DefaultHasher::new();
            primary_str.hash(&mut th);
            let cache_key = LyricsLineCacheKey {
                outline: cfg.render.outline,
                track_hash,
                line_index: line.index,
                text_hash: th.finish(),
                is_active,
                white_scale_bits: self.display_info.white_scale.to_bits(),
                panel_w_bits: panel_w.to_bits(),
                hud_scale_bits: hud_scale.to_bits(),
            };

            let p_fmt = self.text_engine.create_format(
                self.text_engine.english_family(),
                english_font_px,
                if is_active {
                    TextEngine::weight_medium()
                } else {
                    TextEngine::weight_normal()
                },
                false,
                TextAlign::Right,
                true,
                false,
            )?;
            let p_layout = self.text_engine.create_layout(
                primary_str,
                &p_fmt,
                text_w,
                english_font_px * 8.0,
            )?;
            let (_, total_h) = TextEngine::measure_layout(&p_layout);

            measure_inputs.push(LyricMeasureInput {
                index: line.index,
                height: total_h,
            });
            prepared.push(PreparedLyric {
                is_active,
                primary_layout: p_layout,
                total_h,
                cache_key,
            });
        }

        let placed = window.place(&measure_inputs, lyrics_h, hud_scale);

        // 4. Bind slots stably by (track_hash, line.index)
        let mut slot_assignment: [Option<usize>; MAX_LYRICS_LINE_SLOTS] =
            [None; MAX_LYRICS_LINE_SLOTS];
        let mut assigned = vec![false; placed.len()];
        for (p_idx, p) in placed.iter().enumerate() {
            let key = (track_hash, p.index);
            if let Some(s_idx) = self
                .lyrics_tree
                .line_slots
                .iter()
                .position(|s| s.bound_key == Some(key))
            {
                if slot_assignment[s_idx].is_none() {
                    slot_assignment[s_idx] = Some(p_idx);
                    assigned[p_idx] = true;
                }
            }
        }
        for (p_idx, was_assigned) in assigned.iter().enumerate() {
            if *was_assigned {
                continue;
            }
            if let Some(s_idx) = slot_assignment.iter().position(|a| a.is_none()) {
                slot_assignment[s_idx] = Some(p_idx);
            }
        }

        // 5. Redraw only changed line surfaces & trigger 120/144/240 Hz Cubic Ease-Out animations
        for (slot_idx, slot) in self.lyrics_tree.line_slots.iter_mut().enumerate() {
            let Some(p_idx) = slot_assignment[slot_idx] else {
                let _ = slot.hide();
                continue;
            };
            let p_line = &placed[p_idx];
            let item = &prepared[p_idx];

            let req_w = (((panel_w + pad_x * 2.0).ceil() as u32 + 63) & !63)
                .clamp(64, MAX_LYRICS_LINE_SURFACE_W);
            let req_h = (((item.total_h + pad_y * 2.0).ceil() as u32 + 31) & !31)
                .clamp(32, MAX_LYRICS_LINE_SURFACE_H);

            let resized = slot.cache_key.is_some_and(|previous| {
                previous.panel_w_bits != item.cache_key.panel_w_bits
                    || previous.hud_scale_bits != item.cache_key.hud_scale_bits
            });
            let needs_redraw = slot.cache_key != Some(item.cache_key)
                || slot.surface.is_none()
                || slot.surface_w < req_w
                || slot.surface_h < req_h;

            if needs_redraw {
                let need_new_surf =
                    slot.surface.is_none() || slot.surface_w < req_w || slot.surface_h < req_h;
                if need_new_surf {
                    let alloc_w = req_w.max(slot.surface_w).min(MAX_LYRICS_LINE_SURFACE_W);
                    let alloc_h = req_h.max(slot.surface_h).min(MAX_LYRICS_LINE_SURFACE_H);
                    let surface = unsafe {
                        self.dcomp_device.CreateSurface(
                            alloc_w,
                            alloc_h,
                            self.display_info.swapchain_format,
                            DXGI_ALPHA_MODE_PREMULTIPLIED,
                        )
                    }
                    .context("DComposition::CreateSurface(lyrics_line) failed")?;
                    unsafe {
                        slot.visual.SetContent(&surface)?;
                    }
                    slot.surface = Some(surface);
                    slot.surface_w = alloc_w;
                    slot.surface_h = alloc_h;
                } else if !slot.visible {
                    if let Some(ref surface) = slot.surface {
                        unsafe {
                            slot.visual.SetContent(surface)?;
                        }
                    }
                }

                if let Some(ref surface) = slot.surface {
                    // Right-align text inside the surface so scale pivot stays anchored on right edge
                    let draw_x = (slot.surface_w as f32 - pad_x - text_w).max(0.0);
                    let draw_y = pad_y;
                    let fg_hex = if item.is_active { 0xFAFAFA } else { 0xE5E5E5 };

                    draw_on_surface(surface, slot.surface_w, slot.surface_h, |ctx| {
                        let _ = self.text_engine.draw_outlined_layout(
                            ctx,
                            &item.primary_layout,
                            draw_x,
                            draw_y,
                            self.display_info.hex(fg_hex, 1.0),
                            outline_color(&self.display_info, 0.88),
                            if item.is_active {
                                1.4 * hud_scale
                            } else {
                                1.1 * hud_scale
                            },
                            if item.is_active { 1.2 * hud_scale } else { 0.0 },
                        );
                        Ok(())
                    })?;
                }
                slot.cache_key = Some(item.cache_key);
            } else if !slot.visible {
                if let Some(ref surface) = slot.surface {
                    unsafe {
                        slot.visual.SetContent(surface)?;
                    }
                }
            }

            let target_x = (panel_w + pad_x * 2.0) - slot.surface_w as f32;
            let target_y = p_line.top - pad_y;
            let pivot_x = slot.surface_w as f32 - pad_x;
            let pivot_y = pad_y + item.total_h * 0.5;
            let is_new = !slot.has_state || slot.bound_key != Some((track_hash, p_line.index));

            unsafe {
                slot.visual.SetOffsetX2(target_x)?;
                slot.scale_transform.SetCenterX2(pivot_x)?;
                slot.scale_transform.SetCenterY2(pivot_y)?;
            }

            if is_new {
                let fade_dur = 0.18;
                let anim_fade = unsafe {
                    create_cubic_ease_out(&self.dcomp_device, 0.0, p_line.target_opacity, fade_dur)
                }?;
                unsafe {
                    slot.visual.SetOffsetY2(target_y)?;
                    slot.effect_group.SetOpacity(&anim_fade)?;
                    slot.scale_transform.SetScaleX2(p_line.target_scale)?;
                    slot.scale_transform.SetScaleY2(p_line.target_scale)?;
                }
                slot.y_start = target_y;
                slot.y_end = target_y;
                slot.y_time = now;
                slot.y_dur = 0.0;
                slot.op_start = 0.0;
                slot.op_end = p_line.target_opacity;
                slot.op_time = now;
                slot.op_dur = fade_dur;
                slot.sc_start = p_line.target_scale;
                slot.sc_end = p_line.target_scale;
                slot.sc_time = now;
                slot.sc_dur = 0.0;
                slot.has_state = true;
            } else {
                let cur_y =
                    eval_cubic_ease_out(slot.y_start, slot.y_end, slot.y_time, slot.y_dur, now);
                let cur_op =
                    eval_cubic_ease_out(slot.op_start, slot.op_end, slot.op_time, slot.op_dur, now);
                let cur_sc =
                    eval_cubic_ease_out(slot.sc_start, slot.sc_end, slot.sc_time, slot.sc_dur, now);

                if resized || (target_y - slot.y_end).abs() > 0.5 {
                    let start = if resized { target_y } else { cur_y };
                    let anim_y = unsafe {
                        create_cubic_ease_out(&self.dcomp_device, start, target_y, scroll_dur)
                    }?;
                    unsafe {
                        slot.visual.SetOffsetY(&anim_y)?;
                    }
                    slot.y_start = start;
                    slot.y_end = target_y;
                    slot.y_time = now;
                    slot.y_dur = scroll_dur;
                }

                if (p_line.target_opacity - slot.op_end).abs() > 0.01 {
                    let anim_op = unsafe {
                        create_cubic_ease_out(
                            &self.dcomp_device,
                            cur_op,
                            p_line.target_opacity,
                            op_dur,
                        )
                    }?;
                    unsafe {
                        slot.effect_group.SetOpacity(&anim_op)?;
                    }
                    slot.op_start = cur_op;
                    slot.op_end = p_line.target_opacity;
                    slot.op_time = now;
                    slot.op_dur = op_dur;
                }

                if (p_line.target_scale - slot.sc_end).abs() > 0.005 {
                    let anim_sx = unsafe {
                        create_cubic_ease_out(
                            &self.dcomp_device,
                            cur_sc,
                            p_line.target_scale,
                            op_dur,
                        )
                    }?;
                    let anim_sy = unsafe {
                        create_cubic_ease_out(
                            &self.dcomp_device,
                            cur_sc,
                            p_line.target_scale,
                            op_dur,
                        )
                    }?;
                    unsafe {
                        slot.scale_transform.SetScaleX(&anim_sx)?;
                        slot.scale_transform.SetScaleY(&anim_sy)?;
                    }
                    slot.sc_start = cur_sc;
                    slot.sc_end = p_line.target_scale;
                    slot.sc_time = now;
                    slot.sc_dur = op_dur;
                }
            }

            unsafe {
                slot.visual.SetTransform(&slot.scale_transform)?;
                slot.visual.SetEffect(&slot.effect_group)?;
            }
            slot.bound_key = Some((track_hash, p_line.index));
            slot.visible = true;
        }

        self.lyrics_tree.visible = true;
        self.lyrics_tree.last_state_hash = state_hash;
        unsafe {
            self.dcomp_device.Commit()?;
        }
        Ok(true)
    }

    /// Render the main HUD onto the swapchain-free `IDCompositionVirtualSurface`
    /// (radio caption, police HUD, settings panel, probe status).
    pub fn render_hud_frame(
        &mut self,
        snapshot: &HudSnapshot,
        cfg: &LeonidaConfig,
        dt_sec: f32,
        elapsed_sec: f32,
    ) -> Result<bool> {
        self.sync_config(cfg);
        self.ensure_visual_attached()?;

        let has_hud =
            self.single_swapchain || crate::util::compute_hud_content_hash(snapshot, cfg).is_some();
        if !has_hud {
            if self.hud_has_content {
                unsafe {
                    let _ = self.hud_visual.SetContent(None);
                    let _ = self.hud_surface.Trim(None);
                    self.dcomp_device.Commit()?;
                }
                self.hud_has_content = false;
            }
            return Ok(true);
        }

        let w = self.width as f32;
        let h = self.height as f32;
        let ui_scale = cfg.render.ui_scale.clamp(0.5, 2.5);
        let global_opacity = cfg.render.opacity.clamp(0.0, 1.0);

        let in_front = snapshot.settings.is_some() || snapshot.history.is_some();
        if self.hud_in_front != in_front {
            unsafe {
                self.root_visual.RemoveVisual(&self.hud_visual)?;
                self.root_visual
                    .AddVisual(&self.hud_visual, in_front, None)?;
            }
            self.hud_in_front = in_front;
        }
        if !self.hud_has_content {
            unsafe {
                self.hud_visual.SetContent(&self.hud_surface)?;
            }
            self.hud_has_content = true;
        }

        let hud_surf: IDCompositionSurface = self.hud_surface.cast()?;
        let single = self.single_swapchain;
        let display_info = self.display_info;
        let text_engine = &self.text_engine;
        let overhead_anim = &mut self.overhead_anim;

        let draw_result = draw_on_surface(&hud_surf, self.width, self.height, |ctx| {
            let mut res = Ok(());
            if single && in_front {
                res = res
                    .and(
                        draw_lyrics_inline(ctx, text_engine, &display_info, snapshot, cfg, w, h)
                            .context("draw_lyrics_inline failed"),
                    )
                    .and(
                        draw_overhead_inline(
                            ctx,
                            text_engine,
                            &display_info,
                            overhead_anim,
                            snapshot,
                            cfg,
                            w,
                            h,
                            dt_sec,
                        )
                        .context("draw_overhead_inline failed"),
                    );
            }
            res = res.and(draw_hud_layers(
                ctx,
                text_engine,
                &display_info,
                snapshot,
                cfg,
                w,
                h,
                elapsed_sec,
            ));
            if single && !in_front {
                res = res
                    .and(
                        draw_lyrics_inline(ctx, text_engine, &display_info, snapshot, cfg, w, h)
                            .context("draw_lyrics_inline failed"),
                    )
                    .and(
                        draw_overhead_inline(
                            ctx,
                            text_engine,
                            &display_info,
                            overhead_anim,
                            snapshot,
                            cfg,
                            w,
                            h,
                            dt_sec,
                        )
                        .context("draw_overhead_inline failed"),
                    );
            }
            if snapshot.visible && global_opacity > 0.01 {
                if let Some(probe) = snapshot.probe_status.as_deref().filter(|s| !s.is_empty()) {
                    res = res.and(
                        draw_probe_status_line(
                            ctx,
                            text_engine,
                            &display_info,
                            probe,
                            w,
                            h,
                            ui_scale,
                            global_opacity,
                        )
                        .context("draw_probe_status failed"),
                    );
                }
            }
            res
        });

        unsafe {
            self.dcomp_device.Commit()?;
        }
        draw_result.map(|()| true)
    }

    /// Convenience combined frame update (used by `OverlayHost` / `leonida-preview`).
    pub fn render_frame(
        &mut self,
        snapshot: &HudSnapshot,
        cfg: &LeonidaConfig,
        dt_sec: f32,
        elapsed_sec: f32,
    ) -> Result<bool> {
        let presented = self.render_hud_frame(snapshot, cfg, dt_sec, elapsed_sec)?;
        let _ = self.update_lyrics_only(snapshot, cfg)?;
        let _ = self.update_overhead_only(snapshot, cfg, dt_sec, true)?;
        Ok(presented)
    }
}

impl Drop for DCompRenderer {
    fn drop(&mut self) {
        unsafe {
            let _ = self.dcomp_target.SetRoot(None);
            let _ = self.hud_surface.Trim(None);
            let _ = self.dcomp_device.Commit();
        }
    }
}

pub(crate) fn select_adapter_for_rect(rect: RECT) -> Option<IDXGIAdapter1> {
    let factory: IDXGIFactory2 = unsafe { CreateDXGIFactory1() }.ok()?;
    let mut best_adapter: Option<IDXGIAdapter1> = None;
    let mut best_area: i64 = 0;

    let mut adapter_idx = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(adapter_idx) } {
        adapter_idx += 1;
        let mut output_idx = 0u32;
        while let Ok(output) = unsafe { adapter.EnumOutputs(output_idx) } {
            output_idx += 1;
            if let Ok(desc) = unsafe { output.GetDesc() } {
                let coords = desc.DesktopCoordinates;
                let ox = (rect.right.min(coords.right) - rect.left.max(coords.left)).max(0) as i64;
                let oy = (rect.bottom.min(coords.bottom) - rect.top.max(coords.top)).max(0) as i64;
                let area = ox * oy;
                if area > best_area {
                    best_area = area;
                    best_adapter = Some(adapter.clone());
                }
            }
        }
    }
    best_adapter
}

pub(crate) fn query_display_refresh_hz(rect: RECT) -> u32 {
    use windows::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromRect, DEVMODEW, ENUM_CURRENT_SETTINGS,
        MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
    };
    unsafe {
        let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() {
            let mut mode = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            if EnumDisplaySettingsW(
                windows::core::PCWSTR(info.szDevice.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut mode,
            )
            .as_bool()
                && mode.dmDisplayFrequency >= 30
            {
                return mode.dmDisplayFrequency.clamp(60, 240);
            }
        }
    }
    60
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_probe_status_line(
    ctx: &ID2D1DeviceContext,
    text_engine: &TextEngine,
    display_info: &DisplayColorInfo,
    probe: &str,
    width: f32,
    height: f32,
    ui_scale: f32,
    opacity: f32,
) -> Result<()> {
    let s = (width / 1920.0).min(height / 1080.0) * ui_scale;
    let fmt = text_engine.create_format(
        text_engine.ui_family(),
        12.0 * s,
        TextEngine::weight_normal(),
        false,
        crate::text::TextAlign::Right,
        false,
        false,
    )?;
    text_engine.draw_text_rect(
        ctx,
        probe,
        &fmt,
        D2D_RECT_F {
            left: width * 0.40,
            top: 8.0 * s,
            right: width - 16.0 * s,
            bottom: 28.0 * s,
        },
        display_info.hex(0xA8B0BC, 0.72 * opacity),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_lyrics_inline(
    ctx: &ID2D1DeviceContext,
    text_engine: &TextEngine,
    display_info: &DisplayColorInfo,
    snapshot: &HudSnapshot,
    cfg: &LeonidaConfig,
    width: f32,
    height: f32,
) -> Result<()> {
    if width <= 0.0 || height <= 0.0 {
        return Ok(());
    }
    let global_opacity = cfg.render.opacity.clamp(0.0, 1.0);
    let panel_alpha = (snapshot.lyrics.alpha * global_opacity).clamp(0.0, 1.0);
    let window = LyricsWindow::new(
        &snapshot.lyrics,
        cfg.music.max_visible_lines.min(MAX_LYRICS_LINE_SLOTS),
    );
    let header = header_visible(&snapshot.lyrics, &cfg.music);
    if !snapshot.visible
        || !panel_visible(&snapshot.lyrics, &cfg.music, global_opacity)
        || (!header && window.lines.is_empty())
    {
        return Ok(());
    }

    let LyricsViewport {
        hud_scale,
        pad_x,
        panel_x,
        panel_w,
        lyrics_y,
        lyrics_h,
        veil_left,
        veil_top,
        veil_bottom,
        ..
    } = LyricsViewport::new(
        width,
        height,
        cfg.render.ui_scale,
        &cfg.music,
        header,
        !window.lines.is_empty(),
    );

    let _ = draw_contrast_veil(
        ctx,
        display_info,
        D2D_RECT_F {
            left: veil_left,
            top: veil_top,
            right: width,
            bottom: veil_bottom,
        },
        panel_alpha,
    );
    if header {
        let _ = draw_lyrics_header(
            ctx,
            text_engine,
            display_info,
            &snapshot.lyrics.track_title,
            &snapshot.lyrics.artist,
            panel_x,
            lyrics_y - 10.0 * hud_scale,
            panel_w,
            hud_scale,
            panel_alpha,
        );
    }

    if window.lines.is_empty() || lyrics_h <= 0.0 {
        return Ok(());
    }

    let english_font_px = 25.0 * hud_scale;
    let text_w = (panel_w - 8.0 * hud_scale).max(1.0);

    struct InlineLyric {
        is_active: bool,
        primary_layout: windows::Win32::Graphics::DirectWrite::IDWriteTextLayout,
        total_h: f32,
    }

    let mut prepared = Vec::with_capacity(window.lines.len());
    let mut measure_inputs = Vec::with_capacity(window.lines.len());

    for line in window.lines {
        let is_active = window.active == Some(line.index);
        let (primary_str, _) = select_lyric_lines(&line.source, cfg.music.display);
        if primary_str.is_empty() {
            continue;
        }

        let p_fmt = text_engine.create_format(
            text_engine.english_family(),
            english_font_px,
            if is_active {
                TextEngine::weight_medium()
            } else {
                TextEngine::weight_normal()
            },
            false,
            TextAlign::Right,
            true,
            false,
        )?;
        let p_layout =
            text_engine.create_layout(primary_str, &p_fmt, text_w, english_font_px * 8.0)?;
        let (_, total_h) = TextEngine::measure_layout(&p_layout);

        measure_inputs.push(LyricMeasureInput {
            index: line.index,
            height: total_h,
        });
        prepared.push(InlineLyric {
            is_active,
            primary_layout: p_layout,
            total_h,
        });
    }

    let placed = window.place(&measure_inputs, lyrics_h, hud_scale);
    let mut prev_transform = Matrix3x2::identity();
    unsafe {
        ctx.GetTransform(&mut prev_transform);
        ctx.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: panel_x - pad_x,
                top: lyrics_y,
                right: panel_x + panel_w + pad_x,
                bottom: lyrics_y + lyrics_h,
            },
            D2D1_ANTIALIAS_MODE_ALIASED,
        );
    }

    let draw_x = panel_x + panel_w - text_w;
    let pivot_x = panel_x + panel_w;
    for (p_line, item) in placed.iter().zip(prepared.iter()) {
        let line_alpha = (p_line.target_opacity * panel_alpha).clamp(0.0, 1.0);
        if line_alpha <= 0.01 {
            continue;
        }
        let draw_y = lyrics_y + p_line.top;
        let pivot_y = draw_y + item.total_h * 0.5;
        let s = p_line.target_scale;
        let scale_mat = Matrix3x2 {
            M11: s,
            M12: 0.0,
            M21: 0.0,
            M22: s,
            M31: pivot_x * (1.0 - s),
            M32: pivot_y * (1.0 - s),
        };
        unsafe {
            ctx.SetTransform(&(scale_mat * prev_transform));
        }

        let fg_hex = if item.is_active { 0xFAFAFA } else { 0xE5E5E5 };
        let _ = text_engine.draw_outlined_layout(
            ctx,
            &item.primary_layout,
            draw_x,
            draw_y,
            display_info.hex(fg_hex, line_alpha),
            outline_color(display_info, 0.88 * line_alpha),
            if item.is_active {
                1.4 * hud_scale
            } else {
                1.1 * hud_scale
            },
            if item.is_active { 1.2 * hud_scale } else { 0.0 },
        );
    }

    unsafe {
        ctx.SetTransform(&prev_transform);
        ctx.PopAxisAlignedClip();
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_overhead_inline(
    ctx: &ID2D1DeviceContext,
    text_engine: &TextEngine,
    display_info: &DisplayColorInfo,
    overhead_anim: &mut OverheadAnimator,
    snapshot: &HudSnapshot,
    cfg: &LeonidaConfig,
    width: f32,
    height: f32,
    dt_sec: f32,
) -> Result<()> {
    let global_opacity = cfg.render.opacity.clamp(0.0, 1.0);
    let incoming = if snapshot.visible
        && global_opacity > 0.01
        && cfg.npc.display != ChannelDisplayMode::Off
    {
        snapshot.overhead_captions.as_slice()
    } else {
        &[]
    };
    overhead_anim.step(incoming, &cfg.npc, dt_sec);

    if width <= 0.0 || height <= 0.0 {
        return Ok(());
    }

    let ui_scale = cfg.render.ui_scale.clamp(0.5, 2.5);
    let hud_scale = (width / 1920.0).min(height / 1080.0) * ui_scale;
    let pad_px = (12.0 * hud_scale).ceil().max(8.0);
    let max_box_w = (OVERHEAD_MAX_BOX_W_1080P * hud_scale)
        .min(width * 0.38)
        .min(MAX_OVERHEAD_SURFACE_W as f32 - 2.0 * pad_px);

    let resolved = overhead_anim.resolved_captions();
    let limit = cfg.npc.max_simultaneous.clamp(1, MAX_OVERHEAD_SLOTS);

    struct InlineOverhead {
        entity_id: u32,
        anchor_x: f32,
        anchor_y: f32,
        alpha: f32,
        target_scale: f32,
        layout: OverheadLayout,
    }

    let mut prepared: Vec<InlineOverhead> = Vec::with_capacity(limit);
    let mut box_inputs: Vec<OverheadBoxInput> = Vec::with_capacity(limit);
    let mut ref_font_px = compute_overhead_font_px(
        width,
        height,
        ui_scale,
        snapshot.native_subtitle_size,
        &cfg.npc,
        1.0,
    );

    for cap in &resolved {
        if prepared.len() >= limit {
            break;
        }
        let alpha = (cap.alpha * global_opacity).clamp(0.0, 1.0);
        if alpha <= 0.01 {
            continue;
        }
        let (primary_str, secondary_str) = select_overhead_lines(&cap.source, cfg.npc.display);
        if primary_str.is_empty() {
            continue;
        }

        let base_font_px = compute_overhead_font_px(
            width,
            height,
            ui_scale,
            snapshot.native_subtitle_size,
            &cfg.npc,
            1.0,
        );
        ref_font_px = base_font_px;
        let font_px = base_font_px.round().max(12.0);
        let target_scale = cap.distance_scale.clamp(0.60, MAX_DISTANCE_SCALE);
        let layout = OverheadLayout::new(
            text_engine,
            (primary_str, secondary_str),
            font_px,
            max_box_w,
            height,
            hud_scale,
            MAX_DISTANCE_SCALE,
        )?;
        let (_, _, anchor_gap) = overhead_backdrop_metrics(layout.font_px, cfg.npc.style);

        box_inputs.push(OverheadBoxInput {
            entity_id: cap.entity_id,
            anchor_x: cap.screen_x * width,
            anchor_y: cap.screen_y * height,
            width: layout.width * target_scale,
            height: (layout.height + anchor_gap) * target_scale,
            distance_m: cap.distance_m,
        });
        prepared.push(InlineOverhead {
            entity_id: cap.entity_id,
            anchor_x: cap.screen_x * width,
            anchor_y: cap.screen_y * height,
            alpha,
            target_scale,
            layout,
        });
    }

    if prepared.is_empty() {
        return Ok(());
    }

    let gap = overhead_layout_gap(ref_font_px, hud_scale, cfg.npc.style);
    let placed = solve_overhead_layout_ex(&box_inputs, width, height, gap);
    let safe_margin_x = width * 0.03;
    let safe_top = height * 0.04;
    let safe_bottom = height * 0.78;
    let mut prev_transform = Matrix3x2::identity();
    unsafe {
        ctx.GetTransform(&mut prev_transform);
    }

    for p_box in &placed {
        let Some(item) = prepared.iter().find(|p| p.entity_id == p_box.entity_id) else {
            continue;
        };
        let max_x = (width - safe_margin_x - p_box.rect.w).max(safe_margin_x);
        let ideal_x = (item.anchor_x - p_box.rect.w * 0.5).clamp(safe_margin_x, max_x);
        let bottom = (safe_bottom - p_box.rect.h).max(safe_top);
        let ideal_y = (item.anchor_y - p_box.rect.h).clamp(safe_top, bottom);
        let (smooth_off_x, smooth_off_y) = overhead_anim.smooth_layout_offset(
            item.entity_id,
            p_box.rect.x - ideal_x,
            p_box.rect.y - ideal_y,
            dt_sec,
        );
        let draw_rect_x = ideal_x + smooth_off_x;
        let draw_rect_y = ideal_y + smooth_off_y;

        let (_, _, anchor_gap) = overhead_backdrop_metrics(item.layout.font_px, cfg.npc.style);
        let pivot_x = draw_rect_x + p_box.rect.w * 0.5;
        let pivot_y = draw_rect_y + p_box.rect.h;
        let draw_x = pivot_x - max_box_w * 0.5;
        let draw_y = pivot_y - (item.layout.height + anchor_gap);
        let inv_scale = 1.0 / item.target_scale.max(0.5);
        let anchor_dx = (item.anchor_x - pivot_x) * inv_scale;
        let anchor_dy = (item.anchor_y - pivot_y) * inv_scale;
        let s = item.target_scale;
        let scale_mat = Matrix3x2 {
            M11: s,
            M12: 0.0,
            M21: 0.0,
            M22: s,
            M31: pivot_x * (1.0 - s),
            M32: pivot_y * (1.0 - s),
        };
        unsafe {
            ctx.SetTransform(&(scale_mat * prev_transform));
        }

        draw_overhead_styled(
            ctx,
            text_engine,
            display_info,
            &item.layout,
            draw_x,
            draw_y,
            max_box_w,
            cfg.npc.style,
            cfg.npc.background_opacity,
            anchor_dx,
            anchor_dy,
            item.alpha,
            true,
            item.entity_id,
        )?;
    }

    unsafe {
        ctx.SetTransform(&prev_transform);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn draw_hud_layers(
    ctx: &ID2D1DeviceContext,
    text: &TextEngine,
    display: &DisplayColorInfo,
    snap: &HudSnapshot,
    cfg: &LeonidaConfig,
    width: f32,
    height: f32,
    elapsed: f32,
) -> Result<()> {
    let opacity = cfg.render.opacity.clamp(0.0, 1.0);
    if width <= 0.0 || height <= 0.0 {
        return Ok(());
    }
    let panels = || {
        if let Some(panel) = &snap.settings {
            crate::settings::draw(ctx, text, display, panel, width, height).context("settings")?;
        }
        if let Some(history) = &snap.history {
            crate::history::draw(
                ctx,
                text,
                display,
                history,
                width,
                height,
                cfg.render.ui_scale,
                cfg.history.background_opacity,
            )
            .context("dialogue history")?;
        }
        Ok(())
    };
    if !snap.visible || opacity <= 0.01 {
        return panels();
    }
    let ui_scale = cfg.render.ui_scale.clamp(0.5, 2.5);
    let painter = Broadcasts {
        ctx,
        text,
        display,
        width,
        height,
        ui_scale,
        native_size: snap.native_subtitle_size,
        cfg: &cfg.radio,
    };
    let view = PoliceView::from_hud(snap, cfg);
    let radio = painter.radio(&snap.radio_caption, opacity);
    let dispatch = painter.dispatch(&view, cfg.police.caption_bottom_margin_px);
    let board = draw_tactical_board(ctx, text, display, &view, width, height, ui_scale, elapsed);
    radio
        .context("car radio")
        .and(dispatch.context("dispatch speech"))
        .and(board.context("tactical board"))
        .and(panels())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overhead_surface_holds_wrapped_dialogue_at_4k() -> Result<()> {
        let text = TextEngine::new(None, None, None)?;
        let lines = (
            "I've been waiting on this corner for almost an hour. Do you see that cafe with the blue sign right next to the bookstore? I'll meet you at the front door.",
            None,
        );
        for (height, scale, width, size) in [
            (1080.0, 1.0, 460.0, 26.0),
            (2160.0, 2.0, 920.0, 52.0),
            (2160.0, 2.0, 920.0, 130.0),
        ] {
            let layout =
                OverheadLayout::new(&text, lines, size, width, height, scale, MAX_DISTANCE_SCALE)?;
            let pad = 12.0 * scale;
            let (w, h) = overhead_surface_size(layout.width, layout.height, pad);
            assert!(w <= MAX_OVERHEAD_SURFACE_W);
            assert!(h <= MAX_OVERHEAD_SURFACE_H);
            assert!(w as f32 >= layout.width + pad * 2.0);
            let screen_w = height * 16.0 / 9.0;
            let input = OverheadBoxInput {
                entity_id: 1,
                anchor_x: 0.5 * screen_w,
                anchor_y: 0.5 * height,
                width: layout.width * MAX_DISTANCE_SCALE,
                height: layout.height * MAX_DISTANCE_SCALE,
                distance_m: 1.0,
            };
            let boxes = solve_overhead_layout_ex(
                &[input],
                screen_w,
                height,
                overhead_layout_gap(size, scale, NpcCaptionStyle::Mist),
            );
            assert_eq!(boxes.len(), 1);
            assert!(boxes[0].rect.y + boxes[0].rect.h < 0.45 * height);
            if size <= 52.0 {
                assert_eq!(layout.font_px, size);
            }
        }
        Ok(())
    }

    #[test]
    fn lyrics_layout_respects_native_status_and_caption_bands() {
        for (w, h) in [
            (640.0, 480.0),
            (1024.0, 768.0),
            (1280.0, 720.0),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
            (3840.0, 2160.0),
            (5120.0, 1440.0),
        ] {
            for scale in [0.5, 1.0, 1.5, 2.5] {
                for (width_px, right_margin_px) in [(440.0, 36.0), (1.0, 0.0), (7000.0, 7000.0)] {
                    let music = MusicLyricsConfig {
                        width_px,
                        right_margin_px,
                        ..MusicLyricsConfig::default()
                    };
                    for (header, lines) in [(true, true), (false, true), (true, false)] {
                        let p = LyricsViewport::new(w, h, scale, &music, header, lines);
                        assert!(p.panel_x - p.pad_x >= w * 0.67 - 0.01);
                        assert!(p.panel_x + p.panel_w + p.pad_x <= w + 0.01);
                        assert!(p.panel_w + 2.0 * p.pad_x <= MAX_LYRICS_LINE_SURFACE_W as f32);
                        assert!(p.veil_top >= h * 0.26);
                        assert!(p.veil_bottom <= h * 0.69);
                        assert!(p.lyrics_y >= p.veil_top);
                        assert!(p.lyrics_y + p.lyrics_h <= p.veil_bottom);
                        assert_eq!(p.lyrics_h > 0.0, lines);
                        if header {
                            assert!(p.lyrics_y - p.veil_top >= 104.0 * p.hud_scale - 0.01);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn lyrics_hashes_follow_layout_track_and_focus_not_playback_progress() {
        let mut panel = LyricsPanelState {
            track_title: "Coast".into(),
            lines: [12, 13]
                .into_iter()
                .map(|index| leonida_core::LyricsLine {
                    index,
                    start_sec: index as f32,
                    end_sec: index as f32 + 0.5,
                    source: index.to_string(),
                    is_active: false,
                    progress: 0.0,
                })
                .collect(),
            ..LyricsPanelState::default()
        };
        let key = |panel: &LyricsPanelState, cfg: &LeonidaConfig, width| {
            let window = LyricsWindow::new(panel, cfg.music.max_visible_lines);
            LyricsHashes::new(panel, &window, cfg, (width, 1080), 1.0, 1.0)
        };
        let mut cfg = LeonidaConfig::default();
        let initial = key(&panel, &cfg, 1920);
        panel.position_sec = 10.0;
        assert_eq!(initial.state, key(&panel, &cfg, 1920).state);
        panel.position_sec = 12.6;
        let bridge = key(&panel, &cfg, 1920);
        assert_ne!(initial.state, bridge.state);
        assert_eq!(initial.chrome, bridge.chrome);
        panel.active_index = Some(13);
        let singing = key(&panel, &cfg, 1920);
        assert_ne!(bridge.state, singing.state);
        assert_eq!(bridge.chrome, singing.chrome);
        cfg.music.max_visible_lines = 9;
        let count = key(&panel, &cfg, 1920);
        assert_ne!(singing.state, count.state);
        assert_eq!(singing.chrome, count.chrome);
        cfg.music.right_margin_px += 1.0;
        let moved = key(&panel, &cfg, 1920);
        cfg.music.width_px += 0.1;
        let widened = key(&panel, &cfg, 1920);
        let resized = key(&panel, &cfg, 1440);
        for (before, after) in [(&count, &moved), (&moved, &widened), (&widened, &resized)] {
            assert_ne!(before.chrome, after.chrome);
            assert_ne!(before.state, after.state);
            assert_eq!(before.track, after.track);
        }
        panel.station_name = "Another station".into();
        let switched = key(&panel, &cfg, 1440);
        assert_ne!(resized.track, switched.track);
        assert_ne!(resized.chrome, switched.chrome);
        assert_ne!(resized.state, switched.state);
        cfg.music.show_header_card = !cfg.music.show_header_card;
        let toggled = key(&panel, &cfg, 1440);
        assert_ne!(switched.chrome, toggled.chrome);
        assert_ne!(switched.state, toggled.state);
        assert_eq!(switched.track, toggled.track);
    }

    #[test]
    fn device_recovery_keeps_transient_present_and_layout_errors_separate() {
        let lost = |code| {
            let err =
                anyhow::Error::new(windows::core::Error::from_hresult(code)).context("render HUD");
            DCompRenderer::device_lost(&err)
        };
        assert!(lost(DXGI_ERROR_DEVICE_REMOVED));
        assert!(lost(DXGI_ERROR_DEVICE_RESET));
        assert!(lost(D2DERR_RECREATE_TARGET));
        assert!(!lost(
            windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING
        ));
        assert!(!DCompRenderer::device_lost(&anyhow::anyhow!(
            "font unavailable"
        )));
    }
}
