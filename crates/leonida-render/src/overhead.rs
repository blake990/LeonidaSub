//! Readable, jitter-free 3D overhead pedestrian captions.
//!
//! Styles:
//! - `mist` (default): feathered radial dark ink mist + warm cream text + floating head dot.
//! - `pill`: translucent rounded dark speech pill + downward tail pointer + crisp white text.
//!
//! Motion:
//! - 2D One Euro Filter (shared scalar speed) kills stationary micro-jitter with minimal pan lag.
//! - Continuous high-refresh convergence & bounded velocity prediction bridge ~10–30 Hz game ticks.
//! - Balanced line wrapping eliminates awkward orphan trailing words.

use crate::hdr::DisplayColorInfo;
use crate::text::{solid_brush, TextAlign, TextEngine};
use anyhow::Result;
use leonida_core::config::{ChannelDisplayMode, NpcCaptionStyle, NpcOverheadConfig};
use leonida_core::snapshot::{NativeSubtitleSize, OverheadCaption};
use std::collections::HashMap;
use std::time::Instant;
use windows::core::Interface;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP,
    D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory, ID2D1RenderTarget, D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::IDWriteTextLayout;

/// Reference base font size (at 1080p) aligned with GTA VI native subtitle medium preset.
pub const BASE_NATIVE_SUBTITLE_PX_1080P: f32 = 26.0;
/// Maximum overhead text wrap width at 1080p (widened slightly for balanced 2-line wraps).
pub const OVERHEAD_MAX_BOX_W_1080P: f32 = 500.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl ScreenRect {
    #[inline]
    pub fn intersects(&self, other: &Self, pad: f32) -> bool {
        self.intersects_xy(other, pad, pad)
    }

    #[inline]
    pub fn intersects_xy(&self, other: &Self, pad_x: f32, pad_y: f32) -> bool {
        self.x - pad_x < other.x + other.w
            && self.x + self.w + pad_x > other.x
            && self.y - pad_y < other.y + other.h
            && self.y + self.h + pad_y > other.y
    }
}

/// Separate horizontal and vertical separation gaps for simultaneous overhead speakers.
#[derive(Debug, Clone, Copy)]
pub struct OverheadGap {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone)]
pub struct OverheadBoxInput {
    pub entity_id: u32,
    pub anchor_x: f32,
    pub anchor_y: f32,
    pub width: f32,
    pub height: f32,
    pub distance_m: f32,
}

#[derive(Debug, Clone)]
pub struct PlacedOverheadBox {
    pub entity_id: u32,
    pub rect: ScreenRect,
}

/// 2D One Euro Filter tuned in normalized screen coordinates so behavior matches 1080p, 1440p, and 4K.
/// Uses shared scalar speed (`sqrt(vx^2 + vy^2)`) to avoid diagonal corner lag.
const ONE_EURO_MIN_CUTOFF_HZ: f32 = 2.0;
const ONE_EURO_BETA: f32 = 12.0;
const ONE_EURO_D_CUTOFF_HZ: f32 = 3.0;
const TELEPORT_THRESHOLD_SQ: f32 = 0.15 * 0.15;
const SAMPLE_GAP_RESET_SEC: f32 = 0.25;
const MAX_EXTRAPOLATION_SEC: f32 = 0.095;
const MAX_SCREEN_VELOCITY: f32 = 2.8;
const SETTLE_EPSILON_SQ: f32 = 0.00015 * 0.00015;
const SCALE_SETTLE_EPSILON: f32 = 0.001;

#[inline]
fn smoothing_alpha(cutoff_hz: f32, dt_sec: f32) -> f32 {
    let tau = 1.0 / (2.0 * std::f32::consts::PI * cutoff_hz.max(0.01));
    1.0 / (1.0 + tau / dt_sec.max(1e-4))
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct OneEuroFilter2D {
    x: f32,
    y: f32,
    prev_raw_x: f32,
    prev_raw_y: f32,
    dx: f32,
    dy: f32,
    initialized: bool,
}

impl OneEuroFilter2D {
    pub(crate) fn new(x: f32, y: f32) -> Self {
        Self {
            x,
            y,
            prev_raw_x: x,
            prev_raw_y: y,
            dx: 0.0,
            dy: 0.0,
            initialized: true,
        }
    }

    pub(crate) fn reset(&mut self, x: f32, y: f32) {
        self.x = x;
        self.y = y;
        self.prev_raw_x = x;
        self.prev_raw_y = y;
        self.dx = 0.0;
        self.dy = 0.0;
        self.initialized = true;
    }

    pub(crate) fn filter(&mut self, raw_x: f32, raw_y: f32, dt_sec: f32) -> (f32, f32, f32, f32) {
        if !self.initialized || dt_sec > SAMPLE_GAP_RESET_SEC {
            self.reset(raw_x, raw_y);
            return (raw_x, raw_y, 0.0, 0.0);
        }
        let jump_sq = (raw_x - self.prev_raw_x).powi(2) + (raw_y - self.prev_raw_y).powi(2);
        if jump_sq >= TELEPORT_THRESHOLD_SQ {
            self.reset(raw_x, raw_y);
            return (raw_x, raw_y, 0.0, 0.0);
        }
        let dt = dt_sec.clamp(0.004, SAMPLE_GAP_RESET_SEC);
        let raw_dx =
            ((raw_x - self.prev_raw_x) / dt).clamp(-MAX_SCREEN_VELOCITY, MAX_SCREEN_VELOCITY);
        let raw_dy =
            ((raw_y - self.prev_raw_y) / dt).clamp(-MAX_SCREEN_VELOCITY, MAX_SCREEN_VELOCITY);
        self.prev_raw_x = raw_x;
        self.prev_raw_y = raw_y;

        let a_d = smoothing_alpha(ONE_EURO_D_CUTOFF_HZ, dt);
        self.dx += a_d * (raw_dx - self.dx);
        self.dy += a_d * (raw_dy - self.dy);

        let speed = (self.dx * self.dx + self.dy * self.dy).sqrt();
        let cutoff = ONE_EURO_MIN_CUTOFF_HZ + ONE_EURO_BETA * speed;
        let a_x = smoothing_alpha(cutoff, dt);
        self.x += a_x * (raw_x - self.x);
        self.y += a_x * (raw_y - self.y);
        (self.x, self.y, self.dx, self.dy)
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedOverhead {
    pub caption: OverheadCaption,
}

#[derive(Debug, Clone)]
struct TrackedOverhead {
    caption: OverheadCaption,
    fade: f32,
    filter: OneEuroFilter2D,
    raw_x: f32,
    raw_y: f32,
    filt_x: f32,
    filt_y: f32,
    vel_x: f32,
    vel_y: f32,
    last_sample_time: Instant,
    pred_x: f32,
    pred_y: f32,
    disp_scale: f32,
    disp_alpha: f32,
    layout_off_x: f32,
    layout_off_y: f32,
    layout_target_x: f32,
    layout_target_y: f32,
    layout_off_init: bool,
    last_advance_time: Instant,
    present_this_frame: bool,
}

/// Per-entity fade-in / fade-out, 2D One Euro Filter, and continuous high-refresh tracker.
#[derive(Debug, Default)]
pub struct OverheadAnimator {
    entries: HashMap<u32, TrackedOverhead>,
}

impl OverheadAnimator {
    pub fn step(&mut self, incoming: &[OverheadCaption], cfg: &NpcOverheadConfig, dt_sec: f32) {
        self.step_at_sample(incoming, cfg, dt_sec, Instant::now(), true);
    }

    pub fn step_at(
        &mut self,
        incoming: &[OverheadCaption],
        cfg: &NpcOverheadConfig,
        dt_sec: f32,
        now: Instant,
    ) {
        self.step_at_sample(incoming, cfg, dt_sec, now, true);
    }

    /// Update tracker with optional distinction between fresh script-thread samples and
    /// intermediate high-refresh overlay frames so the One Euro Filter never mistakes
    /// repeated frames for stationary velocity.
    pub fn step_at_sample(
        &mut self,
        incoming: &[OverheadCaption],
        cfg: &NpcOverheadConfig,
        dt_sec: f32,
        now: Instant,
        is_new_sample: bool,
    ) {
        let dt = dt_sec.clamp(0.001, 0.25);
        let fade_in_sec = (cfg.fade_in_ms.max(1) as f32) / 1000.0;
        let fade_out_sec = (cfg.fade_out_ms.max(1) as f32) / 1000.0;
        let follow_alpha = 1.0 - (-dt * 55.0).exp();
        let scale_alpha = 1.0 - (-dt * 28.0).exp();
        let opacity_alpha = 1.0 - (-dt * 12.0).exp();

        for entry in self.entries.values_mut() {
            entry.present_this_frame = false;
        }

        for cap in incoming {
            if let Some(entry) = self.entries.get_mut(&cap.entity_id) {
                entry.present_this_frame = true;
                let sample_moved = (cap.screen_x - entry.raw_x).powi(2)
                    + (cap.screen_y - entry.raw_y).powi(2)
                    > 1e-10;
                if is_new_sample || sample_moved {
                    let sample_dt = now
                        .saturating_duration_since(entry.last_sample_time)
                        .as_secs_f32();
                    let jump_sq = (cap.screen_x - entry.filt_x).powi(2)
                        + (cap.screen_y - entry.filt_y).powi(2);
                    let (fx, fy, vx, vy) =
                        entry.filter.filter(cap.screen_x, cap.screen_y, sample_dt);
                    entry.raw_x = cap.screen_x;
                    entry.raw_y = cap.screen_y;
                    entry.filt_x = fx;
                    entry.filt_y = fy;
                    entry.vel_x = vx;
                    entry.vel_y = vy;
                    entry.last_sample_time = now;
                    if jump_sq >= TELEPORT_THRESHOLD_SQ || sample_dt > SAMPLE_GAP_RESET_SEC {
                        entry.pred_x = fx;
                        entry.pred_y = fy;
                        entry.disp_scale = cap.distance_scale;
                    }
                }

                let age = now
                    .saturating_duration_since(entry.last_sample_time)
                    .as_secs_f32();
                let extrap_dt = age.min(MAX_EXTRAPOLATION_SEC);
                // Smoothly taper velocity past 55ms so stops never overshoot.
                let vel_decay = if age <= 0.055 {
                    1.0
                } else {
                    (1.0 - (age - 0.055) / 0.06).clamp(0.0, 1.0)
                };
                let target_x = entry.filt_x + entry.vel_x * extrap_dt * vel_decay;
                let target_y = entry.filt_y + entry.vel_y * extrap_dt * vel_decay;
                entry.pred_x += (target_x - entry.pred_x) * follow_alpha;
                entry.pred_y += (target_y - entry.pred_y) * follow_alpha;
                entry.disp_scale += (cap.distance_scale - entry.disp_scale) * scale_alpha;
                entry.disp_alpha += (cap.alpha - entry.disp_alpha) * opacity_alpha;
                entry.last_advance_time = now;

                entry.caption = cap.clone();
                entry.fade = (entry.fade + dt / fade_in_sec).min(1.0);
            } else {
                self.entries.insert(
                    cap.entity_id,
                    TrackedOverhead {
                        caption: cap.clone(),
                        fade: (dt / fade_in_sec).min(1.0),
                        filter: OneEuroFilter2D::new(cap.screen_x, cap.screen_y),
                        raw_x: cap.screen_x,
                        raw_y: cap.screen_y,
                        filt_x: cap.screen_x,
                        filt_y: cap.screen_y,
                        vel_x: 0.0,
                        vel_y: 0.0,
                        last_sample_time: now,
                        pred_x: cap.screen_x,
                        pred_y: cap.screen_y,
                        disp_scale: cap.distance_scale,
                        disp_alpha: cap.alpha,
                        layout_off_x: 0.0,
                        layout_off_y: 0.0,
                        layout_target_x: 0.0,
                        layout_target_y: 0.0,
                        layout_off_init: false,
                        last_advance_time: now,
                        present_this_frame: true,
                    },
                );
            }
        }

        self.entries.retain(|_, entry| {
            if !entry.present_this_frame {
                entry.fade = (entry.fade - dt / fade_out_sec).max(0.0);
            }
            entry.fade > 0.001
        });
    }

    /// Smoothly glide only the overlap-solver offset `(dx, dy)` relative to a speaker's head
    /// anchor, so camera pans stay tight while nudges never snap abruptly in a single frame.
    pub fn smooth_layout_offset(
        &mut self,
        entity_id: u32,
        target_dx: f32,
        target_dy: f32,
        dt_sec: f32,
    ) -> (f32, f32) {
        let Some(entry) = self.entries.get_mut(&entity_id) else {
            return (target_dx, target_dy);
        };
        let jump_sq =
            (target_dx - entry.layout_off_x).powi(2) + (target_dy - entry.layout_off_y).powi(2);
        if !entry.layout_off_init || jump_sq > 350.0 * 350.0 {
            entry.layout_off_x = target_dx;
            entry.layout_off_y = target_dy;
            entry.layout_target_x = target_dx;
            entry.layout_target_y = target_dy;
            entry.layout_off_init = true;
            return (target_dx, target_dy);
        }
        let dt = dt_sec.clamp(0.001, 0.25);
        let k = 1.0 - (-dt * 14.0).exp();
        entry.layout_target_x = target_dx;
        entry.layout_target_y = target_dy;
        entry.layout_off_x += (target_dx - entry.layout_off_x) * k;
        entry.layout_off_y += (target_dy - entry.layout_off_y) * k;
        if (target_dx - entry.layout_off_x).abs() < 0.25 {
            entry.layout_off_x = target_dx;
        }
        if (target_dy - entry.layout_off_y).abs() < 0.25 {
            entry.layout_off_y = target_dy;
        }
        (entry.layout_off_x, entry.layout_off_y)
    }

    /// Returns true while any speaker is fading, still converging on a target position/scale/alpha,
    /// gliding a layout nudge, or inside the active velocity extrapolation window.
    pub fn is_animating(&self) -> bool {
        let now = Instant::now();
        self.entries.values().any(|e| {
            if !e.present_this_frame || e.fade < 0.999 {
                return true;
            }
            let age = now
                .saturating_duration_since(e.last_sample_time)
                .as_secs_f32();
            let speed_sq = e.vel_x * e.vel_x + e.vel_y * e.vel_y;
            let extrap_active = age < MAX_EXTRAPOLATION_SEC && speed_sq > 0.0004;
            let pos_err_sq = (e.filt_x - e.pred_x).powi(2) + (e.filt_y - e.pred_y).powi(2);
            let scale_err = (e.caption.distance_scale - e.disp_scale).abs();
            let alpha_err = (e.caption.alpha - e.disp_alpha).abs();
            let layout_err = e.layout_off_init
                && ((e.layout_target_x - e.layout_off_x).abs() > 0.3
                    || (e.layout_target_y - e.layout_off_y).abs() > 0.3);
            extrap_active
                || pos_err_sq > SETTLE_EPSILON_SQ
                || scale_err > SCALE_SETTLE_EPSILON
                || alpha_err > 0.005
                || layout_err
        })
    }

    /// Returns true if any speaker is currently tracked (active or fading out).
    pub fn has_any(&self) -> bool {
        !self.entries.is_empty()
    }

    /// Live speakers get slots before fading captions, nearest first within each group.
    pub fn resolved_captions(&self) -> Vec<OverheadCaption> {
        let mut entries: Vec<_> = self.entries.values().collect();
        entries.sort_by(|a, b| {
            b.present_this_frame
                .cmp(&a.present_this_frame)
                .then_with(|| a.caption.distance_m.total_cmp(&b.caption.distance_m))
                .then_with(|| a.caption.entity_id.cmp(&b.caption.entity_id))
        });
        entries
            .into_iter()
            .map(|e| {
                let mut c = e.caption.clone();
                c.screen_x = e.pred_x;
                c.screen_y = e.pred_y;
                c.distance_scale = e.disp_scale;
                c.alpha = (e.disp_alpha * e.fade).clamp(0.0, 1.0);
                c
            })
            .collect()
    }
}

/// Compute effective pixel font size for an overhead caption.
#[inline]
pub fn compute_overhead_font_px(
    screen_width: f32,
    screen_height: f32,
    ui_scale: f32,
    native_size: NativeSubtitleSize,
    cfg: &NpcOverheadConfig,
    distance_scale: f32,
) -> f32 {
    let hud_scale = (screen_width / 1920.0).min(screen_height / 1080.0) * ui_scale;
    let native_factor = if cfg.follow_native_subtitle_size {
        native_size.scale_factor()
    } else {
        1.0
    };
    let raw = BASE_NATIVE_SUBTITLE_PX_1080P
        * hud_scale
        * native_factor
        * cfg.scale_multiplier.clamp(0.5, 2.5)
        * distance_scale.clamp(0.55, 1.25);
    raw.max(12.0 * hud_scale.max(0.5))
}

const SAFE_TOP: f32 = 0.04;
const RETICLE_TOP: f32 = 0.45;
pub(crate) const MAX_DISTANCE_SCALE: f32 = 1.05;

#[derive(Clone)]
pub(crate) struct OverheadLayout {
    pub primary: IDWriteTextLayout,
    pub secondary: Option<IDWriteTextLayout>,
    pub secondary_y: f32,
    pub font_px: f32,
    pub width: f32,
    pub height: f32,
}

/// Balance line breaks to eliminate lonely orphan trailing words (e.g. `"it."` alone on line 3).
pub fn balance_overhead_lines(
    text: &str,
    max_width: f32,
    mut measure: impl FnMut(&str) -> f32,
) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() <= 1 {
        return words.join(" ");
    }
    let full = words.join(" ");
    if measure(&full) <= max_width {
        return full;
    }

    // Try a balanced 2-line split first.
    let mut best_split: Option<(usize, f32)> = None;
    for i in 1..words.len() {
        let l1 = words[..i].join(" ");
        let l2 = words[i..].join(" ");
        let w1 = measure(&l1);
        let w2 = measure(&l2);
        if w1 <= max_width && w2 <= max_width {
            let orphan_penalty = if words.len() - i == 1 { 500.0 } else { 0.0 };
            let score = (w1 - w2).abs() + orphan_penalty;
            if best_split.is_none_or(|(_, best)| score < best) {
                best_split = Some((i, score));
            }
        }
    }
    if let Some((split, _)) = best_split {
        return format!("{}\n{}", words[..split].join(" "), words[split..].join(" "));
    }

    // Greedy wrap into 3+ lines, then rebalance the last two lines to avoid orphans.
    let mut lines: Vec<Vec<&str>> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for word in words {
        let mut trial = current.clone();
        trial.push(word);
        if !current.is_empty() && measure(&trial.join(" ")) > max_width {
            lines.push(current);
            current = vec![word];
        } else {
            current.push(word);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.len() >= 2 && lines.last().is_some_and(|l| l.len() == 1) {
        let prev_len = lines[lines.len() - 2].len();
        if prev_len >= 3 {
            let moved = lines[lines.len() - 2][prev_len - 1];
            let mut candidate_last = vec![moved];
            candidate_last.extend_from_slice(&lines[lines.len() - 1]);
            if measure(&candidate_last.join(" ")) <= max_width {
                let last_idx = lines.len() - 1;
                lines[last_idx - 1].pop();
                lines[last_idx] = candidate_last;
            }
        }
    }
    lines
        .into_iter()
        .map(|line| line.join(" "))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Clamp a horizontal speech-tail offset so the triangle stays cleanly on the pill's straight bottom edge.
#[inline]
pub fn clamp_tail_offset_x(offset_x: f32, pill_w: f32, corner_r: f32, tail_half_w: f32) -> f32 {
    let limit = (pill_w * 0.5 - corner_r - tail_half_w - 2.0).max(0.0);
    offset_x.clamp(-limit, limit)
}

/// Compute horizontal and vertical radii of the feathered radial ink mist so
/// backdrop drawing and offscreen surface padding share one source of truth (zero clipping).
#[inline]
pub(crate) fn mist_radii(width: f32, height: f32, font_px: f32) -> (f32, f32) {
    let rx = (width * 0.58 + font_px * 1.15).max(font_px * 2.0);
    let ry = (height * 0.64 + font_px * 0.72).max(font_px * 1.35);
    (rx, ry)
}

/// Tasteful Vice City speaker-stripe palette for `NpcCaptionStyle::AccentTag`.
const ACCENT_TAG_PALETTE: [u32; 4] = [0xFF7A66, 0xF4B859, 0x64B5F6, 0x65D8B5];

/// Compute horizontal/vertical backdrop margins needed around the tight text box for a given style.
#[inline]
pub(crate) fn overhead_backdrop_metrics(font_px: f32, style: NpcCaptionStyle) -> (f32, f32, f32) {
    match style {
        // (pad_x, pad_y, anchor_gap_below)
        NpcCaptionStyle::OffsetCallout => (font_px * 0.85, font_px * 0.50, font_px * 1.15),
        NpcCaptionStyle::Mist => (font_px * 1.45, font_px * 0.90, font_px * 0.55),
        NpcCaptionStyle::Pill => (font_px * 0.72, font_px * 0.42, font_px * 0.36),
        NpcCaptionStyle::LightBubble => (font_px * 0.76, font_px * 0.44, font_px * 0.40),
        NpcCaptionStyle::AccentTag => (font_px * 0.82, font_px * 0.42, font_px * 0.46),
        NpcCaptionStyle::BottomStrip => (font_px * 1.15, font_px * 0.44, font_px * 0.42),
        NpcCaptionStyle::NativeBar => (font_px * 0.78, font_px * 0.36, font_px * 0.42),
        NpcCaptionStyle::WarmSand => (font_px * 0.78, font_px * 0.44, font_px * 0.48),
    }
}

/// Compute recommended horizontal & vertical gaps between simultaneous overhead speakers.
#[inline]
pub(crate) fn overhead_layout_gap(
    font_px: f32,
    hud_scale: f32,
    style: NpcCaptionStyle,
) -> OverheadGap {
    let style_extra_x = match style {
        NpcCaptionStyle::Mist | NpcCaptionStyle::BottomStrip => 0.0,
        _ => (font_px * 1.1).min(36.0 * hud_scale),
    };
    let base_x = (font_px * 1.35).max(36.0 * hud_scale).min(54.0 * hud_scale);
    let base_y = (font_px * 0.65).max(18.0 * hud_scale).min(26.0 * hud_scale);
    OverheadGap {
        x: base_x + style_extra_x,
        y: base_y,
    }
}

/// Draw an overhead caption in any of the 8 supported styles + anchor dot/leader line.
/// `anchor_dx` / `anchor_dy` point from the caption's bottom-center anchor slot to the speaker's actual head.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_overhead_styled(
    ctx: &ID2D1DeviceContext,
    text: &TextEngine,
    display: &DisplayColorInfo,
    layout: &OverheadLayout,
    layout_origin_x: f32,
    layout_origin_y: f32,
    max_box_w: f32,
    style: NpcCaptionStyle,
    bg_opacity: f32,
    anchor_dx: f32,
    anchor_dy: f32,
    overall_opacity: f32,
    no_snap: bool,
    entity_id: u32,
) -> Result<()> {
    let font_px = layout.font_px;
    let bg_alpha = (bg_opacity.clamp(0.0, 1.0) * overall_opacity).clamp(0.0, 1.0);
    let center_x = layout_origin_x + max_box_w * 0.5;
    let center_y = layout_origin_y + layout.height * 0.5;
    let text_bottom_y = layout_origin_y + layout.height;
    let (_, _, anchor_gap) = overhead_backdrop_metrics(font_px, style);
    let dot_r = (font_px * 0.14).clamp(2.4, 5.4);
    let dot_x = center_x + anchor_dx;
    let dot_y = text_bottom_y + anchor_gap + anchor_dy;
    let displaced = anchor_dx.abs() > layout.width * 0.45
        || anchor_dy > font_px * 1.1
        || anchor_dy < -font_px * 0.6;

    let dark_outline_r = if bg_opacity < 0.30 {
        (font_px * (0.046 + 0.024 * (1.0 - bg_opacity / 0.30))).clamp(1.0, 2.4)
    } else {
        (font_px * 0.045).clamp(1.0, 1.8)
    };
    let draw_dark_text_pair = |fg: u32, sub: u32, out_r: f32, sh_y: f32| -> Result<()> {
        draw_layout(
            text,
            ctx,
            &layout.primary,
            layout_origin_x,
            layout_origin_y,
            display.hex(fg, overall_opacity),
            display.hex(0x08080C, 0.88 * overall_opacity),
            out_r,
            sh_y,
            no_snap,
        )?;
        if let Some(ref sl) = layout.secondary {
            draw_layout(
                text,
                ctx,
                sl,
                layout_origin_x,
                layout_origin_y + layout.secondary_y,
                display.hex(sub, 0.94 * overall_opacity),
                display.hex(0x08080C, 0.84 * overall_opacity),
                out_r * 0.85,
                sh_y * 0.85,
                no_snap,
            )?;
        }
        Ok(())
    };

    match style {
        NpcCaptionStyle::OffsetCallout => {
            let pad_x = font_px * 0.72;
            let pad_y = font_px * 0.40;
            let pill_w = layout.width + pad_x * 2.0;
            let pill_h = layout.height + pad_y * 2.0;
            let corner_r = (font_px * 0.56).min(pill_h * 0.5);
            let px0 = center_x - pill_w * 0.5;
            let py0 = layout_origin_y - pad_y;
            let px1 = px0 + pill_w;
            let py1 = py0 + pill_h;

            let target_x = dot_x;
            let target_y = dot_y;
            let start_y = if target_y < py0 { py0 } else { py1 - 0.5 };
            let start_x = if displaced {
                center_x + anchor_dx.clamp(-pill_w * 0.34, pill_w * 0.34)
            } else {
                (px1 - pill_w * 0.24).clamp(px0 + corner_r, px1 - corner_r)
            };
            let drop_h = (target_y - start_y).abs();
            let knee_len = (drop_h * 0.45).clamp(6.0, font_px * 0.9);
            let knee_x = target_x;
            let knee_y = if target_y >= start_y {
                (target_y - knee_len).max(start_y)
            } else {
                (target_y + knee_len).min(start_y)
            };
            draw_leader_polyline(
                ctx,
                display,
                &[
                    D2D_POINT_2F {
                        x: start_x,
                        y: start_y,
                    },
                    D2D_POINT_2F {
                        x: knee_x,
                        y: knee_y,
                    },
                    D2D_POINT_2F {
                        x: target_x,
                        y: target_y,
                    },
                ],
                font_px,
                overall_opacity,
            )?;
            draw_anchor_dot(ctx, display, target_x, target_y, dot_r, overall_opacity)?;

            if bg_alpha > 0.01 {
                draw_pill_shadow(ctx, display, px0, py0, px1, py1, corner_r, bg_alpha)?;
                let body = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: px0,
                        top: py0,
                        right: px1,
                        bottom: py1,
                    },
                    radiusX: corner_r,
                    radiusY: corner_r,
                };
                let pill_brush = solid_brush(ctx, display.hex(0x111319, bg_alpha))?;
                unsafe { ctx.FillRoundedRectangle(&body, &pill_brush) };
                let rim_brush = solid_brush(ctx, display.hex(0xFFFFFF, 0.20 * bg_alpha))?;
                unsafe { ctx.DrawRoundedRectangle(&body, &rim_brush, 1.0, None) };
            }
            draw_dark_text_pair(
                0xFFFFFF,
                0xE6E8EE,
                dark_outline_r,
                (font_px * 0.055).clamp(1.1, 2.2),
            )?;
        }
        NpcCaptionStyle::Mist => {
            if bg_alpha > 0.01 {
                let (rx, ry) = mist_radii(layout.width, layout.height, font_px);
                draw_radial_mist(ctx, display, center_x, center_y, rx, ry, bg_alpha)?;
            }
            if displaced {
                let start_x = center_x + anchor_dx.clamp(-layout.width * 0.35, layout.width * 0.35);
                let start_y = if anchor_dy < -font_px * 0.6 {
                    layout_origin_y - font_px * 0.18
                } else {
                    text_bottom_y + font_px * 0.22
                };
                draw_anchor_tether(
                    ctx,
                    display,
                    D2D_POINT_2F {
                        x: start_x,
                        y: start_y,
                    },
                    D2D_POINT_2F { x: dot_x, y: dot_y },
                    font_px,
                    overall_opacity,
                )?;
            }
            draw_anchor_dot(ctx, display, dot_x, dot_y, dot_r, overall_opacity)?;
            draw_dark_text_pair(
                0xFAF4E6,
                0xECE3D0,
                dark_outline_r,
                (font_px * 0.06).clamp(1.2, 2.4),
            )?;
        }
        NpcCaptionStyle::Pill => {
            let pad_x = font_px * 0.72;
            let pad_y = font_px * 0.42;
            let pill_w = layout.width + pad_x * 2.0;
            let pill_h = layout.height + pad_y * 2.0;
            let corner_r = (font_px * 0.54).min(pill_h * 0.5);
            let tail_h = font_px * 0.34;
            let tail_half_w = font_px * 0.32;
            let px0 = center_x - pill_w * 0.5;
            let py0 = layout_origin_y - pad_y;
            let px1 = px0 + pill_w;
            let py1 = py0 + pill_h;

            if displaced {
                let start_x = center_x + anchor_dx.clamp(-pill_w * 0.35, pill_w * 0.35);
                let start_y = if anchor_dy < -font_px * 0.6 { py0 } else { py1 };
                draw_anchor_tether(
                    ctx,
                    display,
                    D2D_POINT_2F {
                        x: start_x,
                        y: start_y,
                    },
                    D2D_POINT_2F { x: dot_x, y: dot_y },
                    font_px,
                    overall_opacity,
                )?;
                draw_anchor_dot(ctx, display, dot_x, dot_y, dot_r, overall_opacity)?;
            }

            if bg_alpha > 0.01 {
                draw_pill_shadow(ctx, display, px0, py0, px1, py1, corner_r, bg_alpha)?;
                let body = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: px0,
                        top: py0,
                        right: px1,
                        bottom: py1,
                    },
                    radiusX: corner_r,
                    radiusY: corner_r,
                };
                let pill_brush = solid_brush(ctx, display.hex(0x14161F, bg_alpha))?;
                unsafe { ctx.FillRoundedRectangle(&body, &pill_brush) };

                draw_vertical_gradient_rect(
                    ctx,
                    display,
                    D2D_RECT_F {
                        left: px0 + 1.0,
                        top: py0 + 1.0,
                        right: px1 - 1.0,
                        bottom: py0 + pill_h * 0.52,
                    },
                    corner_r,
                    0xFFFFFF,
                    0.12 * bg_alpha,
                    0.0,
                )?;

                if !displaced {
                    let clamped_dx = clamp_tail_offset_x(anchor_dx, pill_w, corner_r, tail_half_w);
                    let tip_x = center_x + clamped_dx;
                    let tip_y = py1 + tail_h;
                    draw_triangle(
                        ctx,
                        &pill_brush,
                        D2D_POINT_2F {
                            x: tip_x - tail_half_w,
                            y: py1 - 0.8,
                        },
                        D2D_POINT_2F {
                            x: tip_x + tail_half_w,
                            y: py1 - 0.8,
                        },
                        D2D_POINT_2F { x: tip_x, y: tip_y },
                    )?;
                }

                let rim_brush = solid_brush(ctx, display.hex(0xFFFFFF, 0.24 * bg_alpha))?;
                unsafe { ctx.DrawRoundedRectangle(&body, &rim_brush, 1.0, None) };
            }
            draw_dark_text_pair(
                0xFFFFFF,
                0xE8E8EC,
                dark_outline_r,
                (font_px * 0.055).clamp(1.1, 2.2),
            )?;
        }
        NpcCaptionStyle::LightBubble => {
            let pad_x = font_px * 0.76;
            let pad_y = font_px * 0.44;
            let pill_w = layout.width + pad_x * 2.0;
            let pill_h = layout.height + pad_y * 2.0;
            let corner_r = (font_px * 0.58).min(pill_h * 0.5);
            let px0 = center_x - pill_w * 0.5;
            let py0 = layout_origin_y - pad_y;
            let px1 = px0 + pill_w;
            let py1 = py0 + pill_h;
            let fill_a =
                ((0.45 + 0.50 * bg_opacity.clamp(0.0, 1.0)) * overall_opacity).clamp(0.0, 1.0);

            if displaced {
                let start_x = center_x + anchor_dx.clamp(-pill_w * 0.35, pill_w * 0.35);
                let start_y = if anchor_dy < -font_px * 0.6 { py0 } else { py1 };
                draw_anchor_tether(
                    ctx,
                    display,
                    D2D_POINT_2F {
                        x: start_x,
                        y: start_y,
                    },
                    D2D_POINT_2F { x: dot_x, y: dot_y },
                    font_px,
                    overall_opacity,
                )?;
                draw_anchor_dot(ctx, display, dot_x, dot_y, dot_r, overall_opacity)?;
            }

            if fill_a > 0.02 {
                draw_pill_shadow(ctx, display, px0, py0, px1, py1, corner_r, fill_a * 0.9)?;
                let body = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: px0,
                        top: py0,
                        right: px1,
                        bottom: py1,
                    },
                    radiusX: corner_r,
                    radiusY: corner_r,
                };
                let b_brush = solid_brush(ctx, display.hex(0xF6F3EC, fill_a))?;
                unsafe { ctx.FillRoundedRectangle(&body, &b_brush) };
                if !displaced {
                    let tail_half_w = font_px * 0.28;
                    let clamped_dx = clamp_tail_offset_x(anchor_dx, pill_w, corner_r, tail_half_w);
                    let tip_x = center_x + clamped_dx;
                    draw_triangle(
                        ctx,
                        &b_brush,
                        D2D_POINT_2F {
                            x: tip_x - tail_half_w,
                            y: py1 - 1.0,
                        },
                        D2D_POINT_2F {
                            x: tip_x + tail_half_w,
                            y: py1 - 1.0,
                        },
                        D2D_POINT_2F {
                            x: tip_x,
                            y: py1 + font_px * 0.36,
                        },
                    )?;
                }
            }
            let use_light_fg = bg_opacity < 0.25;
            let (fg, out_col) = if use_light_fg {
                (0xFFFFFF, 0x08080C)
            } else {
                (0x18181D, 0xF6F3EC)
            };
            let out_r = if use_light_fg { dark_outline_r } else { 0.0 };
            draw_layout(
                text,
                ctx,
                &layout.primary,
                layout_origin_x,
                layout_origin_y,
                display.hex(fg, overall_opacity),
                display.hex(out_col, 0.85 * overall_opacity),
                out_r,
                0.0,
                no_snap,
            )?;
            if let Some(ref sl) = layout.secondary {
                draw_layout(
                    text,
                    ctx,
                    sl,
                    layout_origin_x,
                    layout_origin_y + layout.secondary_y,
                    display.hex(fg, 0.86 * overall_opacity),
                    display.hex(out_col, 0.80 * overall_opacity),
                    out_r * 0.8,
                    0.0,
                    no_snap,
                )?;
            }
        }
        NpcCaptionStyle::AccentTag => {
            let accent = ACCENT_TAG_PALETTE[(entity_id as usize) % ACCENT_TAG_PALETTE.len()];
            let stripe_w = (font_px * 0.16).clamp(3.0, 6.0);
            let pad_left = font_px * 0.72 + stripe_w;
            let pad_right = font_px * 0.68;
            let pad_y = font_px * 0.40;
            let card_w = layout.width + pad_left + pad_right;
            let card_h = layout.height + pad_y * 2.0;
            let corner_r = (font_px * 0.16).clamp(3.0, 6.0);
            let px0 = center_x - card_w * 0.5;
            let py0 = layout_origin_y - pad_y;
            let px1 = px0 + card_w;
            let py1 = py0 + card_h;

            if displaced {
                let start_x = center_x + anchor_dx.clamp(-card_w * 0.35, card_w * 0.35);
                let start_y = if anchor_dy < -font_px * 0.6 { py0 } else { py1 };
                draw_anchor_tether(
                    ctx,
                    display,
                    D2D_POINT_2F {
                        x: start_x,
                        y: start_y,
                    },
                    D2D_POINT_2F { x: dot_x, y: dot_y },
                    font_px,
                    overall_opacity,
                )?;
            }
            let tick_brush = solid_brush(ctx, display.hex(accent, 0.96 * overall_opacity))?;
            let tick_rect = D2D_RECT_F {
                left: dot_x - 1.2,
                top: dot_y - font_px * 0.24,
                right: dot_x + 1.2,
                bottom: dot_y + font_px * 0.08,
            };
            unsafe { ctx.FillRectangle(&tick_rect, &tick_brush) };

            if bg_alpha > 0.01 {
                draw_pill_shadow(ctx, display, px0, py0, px1, py1, corner_r, bg_alpha)?;
                let body = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: px0,
                        top: py0,
                        right: px1,
                        bottom: py1,
                    },
                    radiusX: corner_r,
                    radiusY: corner_r,
                };
                let bg_brush = solid_brush(ctx, display.hex(0x12141A, bg_alpha))?;
                unsafe { ctx.FillRoundedRectangle(&body, &bg_brush) };
                let stripe = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: px0,
                        top: py0,
                        right: px0 + stripe_w,
                        bottom: py1,
                    },
                    radiusX: corner_r * 0.5,
                    radiusY: corner_r * 0.5,
                };
                unsafe { ctx.FillRoundedRectangle(&stripe, &tick_brush) };
            }
            draw_dark_text_pair(
                0xF8F9FB,
                0xDCE0E8,
                dark_outline_r,
                (font_px * 0.05).clamp(1.0, 2.0),
            )?;
        }
        NpcCaptionStyle::BottomStrip => {
            let pad_x = font_px * 1.05;
            let pad_y = font_px * 0.36;
            let strip_x0 = center_x - layout.width * 0.5 - pad_x;
            let strip_x1 = center_x + layout.width * 0.5 + pad_x;
            let strip_y0 = layout_origin_y - pad_y;
            let strip_y1 = text_bottom_y + pad_y;

            if displaced {
                let start_x = center_x + anchor_dx.clamp(-layout.width * 0.35, layout.width * 0.35);
                let start_y = if anchor_dy < -font_px * 0.6 {
                    strip_y0
                } else {
                    strip_y1
                };
                draw_anchor_tether(
                    ctx,
                    display,
                    D2D_POINT_2F {
                        x: start_x,
                        y: start_y,
                    },
                    D2D_POINT_2F { x: dot_x, y: dot_y },
                    font_px,
                    overall_opacity,
                )?;
                draw_anchor_dot(ctx, display, dot_x, dot_y, dot_r, overall_opacity)?;
            }

            if bg_alpha > 0.01 {
                draw_horizontal_fade_ribbon(
                    ctx,
                    display,
                    D2D_RECT_F {
                        left: strip_x0,
                        top: strip_y0,
                        right: strip_x1,
                        bottom: strip_y1,
                    },
                    0x0A0B0F,
                    bg_alpha * 0.92,
                )?;
            }
            let line_x0 = center_x - layout.width * 0.5 - font_px * 0.55;
            let line_x1 = center_x + layout.width * 0.5 + font_px * 0.55;
            let notch_x = if displaced {
                center_x
            } else {
                (center_x + anchor_dx).clamp(line_x0 + 18.0, line_x1 - 18.0)
            };
            let notch_half = (font_px * 0.24).clamp(5.0, 9.0);
            let notch_h = (font_px * 0.22).clamp(4.0, 8.0);
            draw_gold_underline_notch(
                ctx,
                display,
                line_x0,
                line_x1,
                strip_y1,
                notch_x,
                notch_half,
                notch_h,
                overall_opacity,
            )?;
            draw_dark_text_pair(
                0xFFFBF2,
                0xEAE2CE,
                dark_outline_r,
                (font_px * 0.055).clamp(1.1, 2.2),
            )?;
        }
        NpcCaptionStyle::NativeBar => {
            let pip_space = font_px * 0.36;
            let pad_x = font_px * 0.60;
            let pad_y = font_px * 0.32;
            let bar_w = layout.width + pad_x * 2.0 + pip_space;
            let bar_h = layout.height + pad_y * 2.0;
            let corner_r = 2.0;
            let px0 = center_x - bar_w * 0.5;
            let py0 = layout_origin_y - pad_y;
            let px1 = px0 + bar_w;
            let py1 = py0 + bar_h;

            if displaced {
                let start_x = center_x + anchor_dx.clamp(-bar_w * 0.35, bar_w * 0.35);
                let start_y = if anchor_dy < -font_px * 0.6 { py0 } else { py1 };
                draw_anchor_tether(
                    ctx,
                    display,
                    D2D_POINT_2F {
                        x: start_x,
                        y: start_y,
                    },
                    D2D_POINT_2F { x: dot_x, y: dot_y },
                    font_px,
                    overall_opacity,
                )?;
            }
            draw_anchor_dot(
                ctx,
                display,
                dot_x,
                dot_y,
                (dot_r * 0.92).max(2.2),
                overall_opacity,
            )?;

            if bg_alpha > 0.01 {
                let body = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: px0,
                        top: py0,
                        right: px1,
                        bottom: py1,
                    },
                    radiusX: corner_r,
                    radiusY: corner_r,
                };
                let bg_brush = solid_brush(ctx, display.hex(0x1A1C24, bg_alpha))?;
                unsafe { ctx.FillRoundedRectangle(&body, &bg_brush) };
                let pip_brush = solid_brush(ctx, display.hex(0xF2B84B, 0.96 * overall_opacity))?;
                let pip_rect = D2D_RECT_F {
                    left: px0 + font_px * 0.32,
                    top: py0 + pad_y * 0.9,
                    right: px0 + font_px * 0.32 + 2.6,
                    bottom: py1 - pad_y * 0.9,
                };
                unsafe { ctx.FillRectangle(&pip_rect, &pip_brush) };
            }
            draw_dark_text_pair(
                0xFFFFFF,
                0xE6E8ED,
                dark_outline_r,
                (font_px * 0.05).clamp(1.0, 2.0),
            )?;
        }
        NpcCaptionStyle::WarmSand => {
            let pad_x = font_px * 0.78;
            let pad_y = font_px * 0.44;
            let pill_w = layout.width + pad_x * 2.0;
            let pill_h = layout.height + pad_y * 2.0;
            let corner_r = (font_px * 0.50).min(pill_h * 0.5);
            let px0 = center_x - pill_w * 0.5;
            let py0 = layout_origin_y - pad_y;
            let px1 = px0 + pill_w;
            let py1 = py0 + pill_h;
            let fill_a =
                ((0.45 + 0.48 * bg_opacity.clamp(0.0, 1.0)) * overall_opacity).clamp(0.0, 1.0);

            if displaced {
                let start_x = center_x + anchor_dx.clamp(-pill_w * 0.35, pill_w * 0.35);
                let start_y = if anchor_dy < -font_px * 0.6 { py0 } else { py1 };
                draw_anchor_tether(
                    ctx,
                    display,
                    D2D_POINT_2F {
                        x: start_x,
                        y: start_y,
                    },
                    D2D_POINT_2F { x: dot_x, y: dot_y },
                    font_px,
                    overall_opacity,
                )?;
            }
            let rim_b = solid_brush(ctx, display.hex(0x1E1A16, 0.85 * overall_opacity))?;
            unsafe {
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: dot_x, y: dot_y },
                        radiusX: dot_r + 1.4,
                        radiusY: dot_r + 1.4,
                    },
                    &rim_b,
                );
                rim_b.SetColor(&display.hex(0xEAE2D3, overall_opacity));
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: dot_x, y: dot_y },
                        radiusX: dot_r,
                        radiusY: dot_r,
                    },
                    &rim_b,
                );
            }

            if fill_a > 0.02 {
                draw_pill_shadow(ctx, display, px0, py0, px1, py1, corner_r, fill_a * 0.85)?;
                let body = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: px0,
                        top: py0,
                        right: px1,
                        bottom: py1,
                    },
                    radiusX: corner_r,
                    radiusY: corner_r,
                };
                let b_brush = solid_brush(ctx, display.hex(0xEAE2D3, fill_a))?;
                unsafe { ctx.FillRoundedRectangle(&body, &b_brush) };
                let border = solid_brush(ctx, display.hex(0x1E1A16, 0.30 * fill_a))?;
                unsafe { ctx.DrawRoundedRectangle(&body, &border, 1.0, None) };
            }
            let use_light_fg = bg_opacity < 0.25;
            let (fg, out_col) = if use_light_fg {
                (0xFFF6E6, 0x08080C)
            } else {
                (0x1E1A16, 0xEAE2D3)
            };
            let out_r = if use_light_fg { dark_outline_r } else { 0.0 };
            draw_layout(
                text,
                ctx,
                &layout.primary,
                layout_origin_x,
                layout_origin_y,
                display.hex(fg, overall_opacity),
                display.hex(out_col, 0.85 * overall_opacity),
                out_r,
                0.0,
                no_snap,
            )?;
            if let Some(ref sl) = layout.secondary {
                draw_layout(
                    text,
                    ctx,
                    sl,
                    layout_origin_x,
                    layout_origin_y + layout.secondary_y,
                    display.hex(fg, 0.86 * overall_opacity),
                    display.hex(out_col, 0.80 * overall_opacity),
                    out_r * 0.8,
                    0.0,
                    no_snap,
                )?;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_pill_shadow(
    ctx: &ID2D1DeviceContext,
    display: &DisplayColorInfo,
    px0: f32,
    py0: f32,
    px1: f32,
    py1: f32,
    corner_r: f32,
    alpha: f32,
) -> Result<()> {
    let sh_brush = solid_brush(ctx, display.hex(0x000000, 0.30 * alpha))?;
    let sh_rect = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: px0 - 1.5,
            top: py0 + 1.5,
            right: px1 + 1.5,
            bottom: py1 + 4.0,
        },
        radiusX: corner_r + 1.5,
        radiusY: corner_r + 1.5,
    };
    unsafe { ctx.FillRoundedRectangle(&sh_rect, &sh_brush) };
    Ok(())
}

fn draw_vertical_gradient_rect(
    ctx: &ID2D1DeviceContext,
    display: &DisplayColorInfo,
    rect: D2D_RECT_F,
    corner_r: f32,
    hex: u32,
    top_a: f32,
    bot_a: f32,
) -> Result<()> {
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: display.hex(hex, top_a),
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: display.hex(hex, bot_a),
        },
    ];
    let rt: ID2D1RenderTarget = ctx.cast()?;
    let coll =
        unsafe { rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) }?;
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: D2D_POINT_2F {
            x: rect.left,
            y: rect.top,
        },
        endPoint: D2D_POINT_2F {
            x: rect.left,
            y: rect.bottom,
        },
    };
    let brush = unsafe { rt.CreateLinearGradientBrush(&props, None, &coll) }?;
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: corner_r,
        radiusY: corner_r,
    };
    unsafe { ctx.FillRoundedRectangle(&rr, &brush) };
    Ok(())
}

fn draw_horizontal_fade_ribbon(
    ctx: &ID2D1DeviceContext,
    display: &DisplayColorInfo,
    rect: D2D_RECT_F,
    hex: u32,
    alpha: f32,
) -> Result<()> {
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: display.hex(hex, 0.0),
        },
        D2D1_GRADIENT_STOP {
            position: 0.16,
            color: display.hex(hex, alpha),
        },
        D2D1_GRADIENT_STOP {
            position: 0.84,
            color: display.hex(hex, alpha),
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: display.hex(hex, 0.0),
        },
    ];
    let rt: ID2D1RenderTarget = ctx.cast()?;
    let coll =
        unsafe { rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) }?;
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: D2D_POINT_2F {
            x: rect.left,
            y: rect.top,
        },
        endPoint: D2D_POINT_2F {
            x: rect.right,
            y: rect.top,
        },
    };
    let brush = unsafe { rt.CreateLinearGradientBrush(&props, None, &coll) }?;
    unsafe { ctx.FillRectangle(&rect, &brush) };
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_gold_underline_notch(
    ctx: &ID2D1DeviceContext,
    display: &DisplayColorInfo,
    x0: f32,
    x1: f32,
    y: f32,
    notch_x: f32,
    notch_half: f32,
    notch_h: f32,
    overall_opacity: f32,
) -> Result<()> {
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: display.hex(0xE8C98F, 0.0),
        },
        D2D1_GRADIENT_STOP {
            position: 0.18,
            color: display.hex(0xE8C98F, 0.92 * overall_opacity),
        },
        D2D1_GRADIENT_STOP {
            position: 0.82,
            color: display.hex(0xE8C98F, 0.92 * overall_opacity),
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: display.hex(0xE8C98F, 0.0),
        },
    ];
    let rt: ID2D1RenderTarget = ctx.cast()?;
    let coll =
        unsafe { rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) }?;
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: D2D_POINT_2F { x: x0, y },
        endPoint: D2D_POINT_2F { x: x1, y },
    };
    let brush = unsafe { rt.CreateLinearGradientBrush(&props, None, &coll) }?;
    let factory: ID2D1Factory = unsafe { ctx.GetFactory() }?;
    let stroke = unsafe {
        factory.CreateStrokeStyle(
            &D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            },
            None,
        )
    }?;
    let pts = [
        D2D_POINT_2F { x: x0, y },
        D2D_POINT_2F {
            x: notch_x - notch_half,
            y,
        },
        D2D_POINT_2F {
            x: notch_x,
            y: y + notch_h,
        },
        D2D_POINT_2F {
            x: notch_x + notch_half,
            y,
        },
        D2D_POINT_2F { x: x1, y },
    ];
    unsafe {
        for seg in pts.windows(2) {
            ctx.DrawLine(seg[0], seg[1], &brush, 1.8, &stroke);
        }
    }
    Ok(())
}

fn draw_leader_polyline(
    ctx: &ID2D1DeviceContext,
    display: &DisplayColorInfo,
    pts: &[D2D_POINT_2F],
    font_px: f32,
    overall_opacity: f32,
) -> Result<()> {
    let factory: ID2D1Factory = unsafe { ctx.GetFactory() }?;
    let style = unsafe {
        factory.CreateStrokeStyle(
            &D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            },
            None,
        )
    }?;
    let shadow_w = (font_px * 0.13).clamp(2.8, 4.8);
    let core_w = (font_px * 0.062).clamp(1.3, 2.4);
    let brush = solid_brush(ctx, display.hex(0x000000, 0.56 * overall_opacity))?;
    unsafe {
        for seg in pts.windows(2) {
            ctx.DrawLine(seg[0], seg[1], &brush, shadow_w, &style);
        }
        brush.SetColor(&display.hex(0xFFFFFF, 0.90 * overall_opacity));
        for seg in pts.windows(2) {
            ctx.DrawLine(seg[0], seg[1], &brush, core_w, &style);
        }
    }
    Ok(())
}

fn draw_anchor_dot(
    ctx: &ID2D1DeviceContext,
    display: &DisplayColorInfo,
    dot_x: f32,
    dot_y: f32,
    dot_r: f32,
    overall_opacity: f32,
) -> Result<()> {
    let brush = solid_brush(ctx, display.hex(0x000000, 0.80 * overall_opacity))?;
    unsafe {
        ctx.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: dot_x, y: dot_y },
                radiusX: dot_r + 1.6,
                radiusY: dot_r + 1.6,
            },
            &brush,
        );
        brush.SetColor(&display.hex(0xFFF6E0, overall_opacity));
        ctx.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: dot_x, y: dot_y },
                radiusX: dot_r,
                radiusY: dot_r,
            },
            &brush,
        );
    }
    Ok(())
}

fn draw_anchor_tether(
    ctx: &ID2D1DeviceContext,
    display: &DisplayColorInfo,
    from: D2D_POINT_2F,
    to: D2D_POINT_2F,
    font_px: f32,
    overall_opacity: f32,
) -> Result<()> {
    let factory: ID2D1Factory = unsafe { ctx.GetFactory() }?;
    let props = D2D1_STROKE_STYLE_PROPERTIES {
        startCap: D2D1_CAP_STYLE_ROUND,
        endCap: D2D1_CAP_STYLE_ROUND,
        lineJoin: D2D1_LINE_JOIN_ROUND,
        ..Default::default()
    };
    let style = unsafe { factory.CreateStrokeStyle(&props, None) }?;
    let shadow_w = (font_px * 0.11).clamp(2.4, 4.4);
    let core_w = (font_px * 0.055).clamp(1.2, 2.2);
    let brush = solid_brush(ctx, display.hex(0x000000, 0.48 * overall_opacity))?;
    unsafe {
        ctx.DrawLine(from, to, &brush, shadow_w, &style);
        brush.SetColor(&display.hex(0xFFF6E0, 0.68 * overall_opacity));
        ctx.DrawLine(from, to, &brush, core_w, &style);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_layout(
    text: &TextEngine,
    ctx: &ID2D1DeviceContext,
    layout: &IDWriteTextLayout,
    x: f32,
    y: f32,
    fg: D2D1_COLOR_F,
    outline: D2D1_COLOR_F,
    outline_r: f32,
    shadow_y: f32,
    no_snap: bool,
) -> Result<()> {
    if no_snap {
        text.draw_outlined_layout_no_snap(ctx, layout, x, y, fg, outline, outline_r, shadow_y)
    } else {
        text.draw_outlined_layout(ctx, layout, x, y, fg, outline, outline_r, shadow_y)
    }
}

fn draw_radial_mist(
    ctx: &ID2D1DeviceContext,
    display: &DisplayColorInfo,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    center_alpha: f32,
) -> Result<()> {
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: display.hex(0x08080C, center_alpha),
        },
        D2D1_GRADIENT_STOP {
            position: 0.56,
            color: display.hex(0x08080C, center_alpha * 0.92),
        },
        D2D1_GRADIENT_STOP {
            position: 0.80,
            color: display.hex(0x08080C, center_alpha * 0.44),
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: display.hex(0x08080C, 0.0),
        },
    ];
    let rt: ID2D1RenderTarget = ctx.cast()?;
    let collection =
        unsafe { rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) }?;
    let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
        center: D2D_POINT_2F { x: cx, y: cy },
        gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
        radiusX: rx,
        radiusY: ry,
    };
    let brush = unsafe { rt.CreateRadialGradientBrush(&props, None, &collection) }?;
    let prev = unsafe {
        let mut m = Matrix3x2::identity();
        ctx.GetTransform(&mut m);
        m
    };
    let _ = prev;
    unsafe {
        ctx.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: rx,
                radiusY: ry,
            },
            &brush,
        );
    }
    Ok(())
}

fn draw_triangle(
    ctx: &ID2D1DeviceContext,
    brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    p0: D2D_POINT_2F,
    p1: D2D_POINT_2F,
    p2: D2D_POINT_2F,
) -> Result<()> {
    let factory: ID2D1Factory = unsafe { ctx.GetFactory() }?;
    let geom = unsafe { factory.CreatePathGeometry() }?;
    let sink = unsafe { geom.Open() }?;
    unsafe {
        sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLines(&[p1, p2]);
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        ctx.FillGeometry(&geom, brush, None);
    }
    Ok(())
}

impl OverheadLayout {
    pub fn new(
        text: &TextEngine,
        lines: (&str, Option<&str>),
        mut font_px: f32,
        max_width: f32,
        screen_height: f32,
        hud_scale: f32,
        max_scale: f32,
    ) -> Result<Self> {
        let available =
            ((RETICLE_TOP - SAFE_TOP) * screen_height - 28.0 * hud_scale - 2.0) / max_scale;
        let layout = |s: &str, px| -> Result<_> {
            let format = text.create_format(
                text.native_family(),
                px,
                TextEngine::weight_medium(),
                false,
                TextAlign::Center,
                true,
                true,
            )?;
            let balanced = balance_overhead_lines(s, max_width, |cand| {
                text.create_layout(cand, &format, max_width * 4.0, px * 4.0)
                    .map(|l| TextEngine::measure_layout(&l).0)
                    .unwrap_or(max_width + 1.0)
            });
            let line = text.create_layout(&balanced, &format, max_width, available)?;
            let (w, h) = TextEngine::measure_layout(&line);
            Ok((line, w, h))
        };

        loop {
            let (primary, pw, ph) = layout(lines.0, font_px)?;
            let (secondary, sw, sh) = match lines.1 {
                Some(s) => {
                    let (line, w, h) = layout(s, (font_px * 0.78).max(11.0))?;
                    (Some(line), w, h)
                }
                None => (None, 0.0, 0.0),
            };
            let secondary_y = ph
                + if secondary.is_some() {
                    3.0 * hud_scale
                } else {
                    0.0
                };
            let height = secondary_y + sh;
            if height <= available || font_px <= 12.0 {
                return Ok(Self {
                    primary,
                    secondary,
                    secondary_y,
                    font_px,
                    width: pw.max(sw).min(max_width),
                    height,
                });
            }
            // Shrinking wrapped lines reduces both their line height and their count.
            font_px = (font_px * (available.max(0.0) / height).sqrt())
                .floor()
                .min(font_px - 1.0)
                .max(12.0);
        }
    }
}

/// Lightweight 2D layout solver for simultaneous overhead speakers.
///
/// - Sorts nearer speakers first so closer NPCs keep their exact head anchor.
/// - Tries a small horizontal nudge first so side-by-side speakers stay at head height
///   instead of launching straight up into the sky when a neighboring line widens.
/// - Falls back to vertical stacking above or below, choosing whichever shift is smallest.
/// - Clamps inside screen safe margins and above the bottom native subtitle zone (`y <= 0.78 * H`).
pub fn solve_overhead_layout(
    inputs: &[OverheadBoxInput],
    screen_w: f32,
    screen_h: f32,
    gap_px: f32,
) -> Vec<PlacedOverheadBox> {
    solve_overhead_layout_ex(
        inputs,
        screen_w,
        screen_h,
        OverheadGap {
            x: gap_px,
            y: gap_px,
        },
    )
}

pub fn solve_overhead_layout_ex(
    inputs: &[OverheadBoxInput],
    screen_w: f32,
    screen_h: f32,
    gap: OverheadGap,
) -> Vec<PlacedOverheadBox> {
    if inputs.is_empty() || screen_w <= 0.0 || screen_h <= 0.0 {
        return Vec::new();
    }

    let mut order: Vec<usize> = (0..inputs.len()).collect();
    order.sort_by(|&a, &b| {
        inputs[a]
            .distance_m
            .partial_cmp(&inputs[b].distance_m)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| inputs[a].entity_id.cmp(&inputs[b].entity_id))
    });

    let safe_margin_x = screen_w * 0.03;
    let safe_top = screen_h * SAFE_TOP;
    let safe_bottom = screen_h * 0.78; // Reserve bottom 22% for GTA VI native story subtitles
    let gap_x = gap.x.max(0.0);
    let gap_y = gap.y.max(0.0);
    let hud_ref = screen_h / 1080.0;

    // Center reticle exclusion zone
    let reticle = ScreenRect {
        x: screen_w * 0.44,
        y: screen_h * RETICLE_TOP,
        w: screen_w * 0.12,
        h: screen_h * 0.10,
    };

    let mut placed: Vec<PlacedOverheadBox> = Vec::with_capacity(inputs.len());
    let mut blocked = Vec::with_capacity(inputs.len() + 1);

    let is_clear = |cand: ScreenRect, placed: &[PlacedOverheadBox]| -> bool {
        !cand.intersects_xy(&reticle, gap_x, gap_y)
            && placed
                .iter()
                .all(|b| !cand.intersects_xy(&b.rect, gap_x, gap_y))
    };

    for idx in order {
        let item = &inputs[idx];
        let max_x = (screen_w - safe_margin_x - item.width).max(safe_margin_x);
        let ideal_x = (item.anchor_x - item.width * 0.5).clamp(safe_margin_x, max_x);
        let bottom = safe_bottom - item.height;
        if bottom < safe_top {
            continue;
        }
        let preferred_y = (item.anchor_y - item.height).clamp(safe_top, bottom);

        // 1. Ideal position directly over speaker head.
        let ideal_rect = ScreenRect {
            x: ideal_x,
            y: preferred_y,
            w: item.width,
            h: item.height,
        };
        if is_clear(ideal_rect, &placed) {
            placed.push(PlacedOverheadBox {
                entity_id: item.entity_id,
                rect: ideal_rect,
            });
            continue;
        }

        // 2. Small horizontal nudge keeps adjacent speakers at head height instead of jumping upward.
        let max_nudge_x = (item.width * 0.55).max(110.0 * hud_ref);
        let mut best_x: Option<(f32, f32)> = None;
        for r in std::iter::once(&reticle).chain(placed.iter().map(|b| &b.rect)) {
            if preferred_y - gap_y < r.y + r.h && preferred_y + item.height + gap_y > r.y {
                for cand_x in [r.x - gap_x - item.width, r.x + r.w + gap_x] {
                    if cand_x < safe_margin_x || cand_x > max_x {
                        continue;
                    }
                    let shift = (cand_x - ideal_x).abs();
                    if shift > max_nudge_x {
                        continue;
                    }
                    let cand_rect = ScreenRect {
                        x: cand_x,
                        y: preferred_y,
                        w: item.width,
                        h: item.height,
                    };
                    if is_clear(cand_rect, &placed)
                        && best_x.is_none_or(|(_, best_shift)| shift < best_shift)
                    {
                        best_x = Some((cand_x, shift));
                    }
                }
            }
        }
        if let Some((nx, _)) = best_x {
            placed.push(PlacedOverheadBox {
                entity_id: item.entity_id,
                rect: ScreenRect {
                    x: nx,
                    y: preferred_y,
                    w: item.width,
                    h: item.height,
                },
            });
            continue;
        }

        // 3. Vertical stacking fallback: pick the closest valid slot (above or below).
        blocked.clear();
        for r in std::iter::once(&reticle).chain(placed.iter().map(|b| &b.rect)) {
            if ideal_x - gap_x < r.x + r.w && ideal_x + item.width + gap_x > r.x {
                blocked.push((r.y - item.height - gap_y, r.y + r.h + gap_y));
            }
        }
        blocked.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));

        let mut y_above = preferred_y;
        for &(lo, hi) in blocked.iter().rev() {
            if lo < y_above && y_above < hi {
                y_above = lo;
            }
        }
        let mut y_below = preferred_y;
        for &(lo, hi) in &blocked {
            if lo < y_below && y_below < hi {
                y_below = hi;
            }
        }

        let above_ok = y_above >= safe_top;
        let below_ok = y_below <= bottom;
        let y = match (above_ok, below_ok) {
            (true, true) => {
                if (preferred_y - y_above) <= (y_below - preferred_y) {
                    y_above
                } else {
                    y_below
                }
            }
            (true, false) => y_above,
            (false, true) => y_below,
            (false, false) => continue,
        };
        placed.push(PlacedOverheadBox {
            entity_id: item.entity_id,
            rect: ScreenRect {
                x: ideal_x,
                y,
                w: item.width,
                h: item.height,
            },
        });
    }

    placed
}

#[allow(clippy::too_many_arguments)]
pub fn draw_overhead_captions(
    ctx: &ID2D1DeviceContext,
    text: &TextEngine,
    display: &DisplayColorInfo,
    captions: &[OverheadCaption],
    native_size: NativeSubtitleSize,
    cfg: &NpcOverheadConfig,
    width: f32,
    height: f32,
    ui_scale: f32,
    global_opacity: f32,
) -> Result<()> {
    if cfg.display == ChannelDisplayMode::Off || captions.is_empty() {
        return Ok(());
    }

    let hud_scale = (width / 1920.0).min(height / 1080.0) * ui_scale;
    let max_box_w = (OVERHEAD_MAX_BOX_W_1080P * hud_scale).min(width * 0.38);

    struct Prepared<'a> {
        caption: &'a OverheadCaption,
        alpha: f32,
        layout: OverheadLayout,
    }

    let mut prepared: Vec<Prepared<'_>> = Vec::new();
    let mut box_inputs: Vec<OverheadBoxInput> = Vec::new();

    for cap in captions {
        if prepared.len() >= cfg.max_simultaneous.max(1) {
            break;
        }
        let alpha = (cap.alpha * global_opacity).clamp(0.0, 1.0);
        if alpha <= 0.01 {
            continue;
        }
        let (primary_str, secondary_str) = select_overhead_lines(&cap.source, cfg.display);
        if primary_str.is_empty() {
            continue;
        }

        let font_px = compute_overhead_font_px(
            width,
            height,
            ui_scale,
            native_size,
            cfg,
            cap.distance_scale,
        );

        let layout = OverheadLayout::new(
            text,
            (primary_str, secondary_str),
            font_px,
            max_box_w,
            height,
            hud_scale,
            1.0,
        )?;

        box_inputs.push(OverheadBoxInput {
            entity_id: cap.entity_id,
            anchor_x: cap.screen_x * width,
            anchor_y: cap.screen_y * height,
            width: layout.width,
            height: layout.height,
            distance_m: cap.distance_m,
        });

        prepared.push(Prepared {
            caption: cap,
            alpha,
            layout,
        });
    }

    let ref_font_px = compute_overhead_font_px(width, height, ui_scale, native_size, cfg, 1.0);
    let gap = overhead_layout_gap(ref_font_px, hud_scale, cfg.style);
    let placed = solve_overhead_layout_ex(&box_inputs, width, height, gap);

    // Draw styled backdrop (feathered ink mist or rounded speech pill) + text + anchor dot/tether
    for p_box in placed {
        let Some(item) = prepared
            .iter()
            .find(|p| p.caption.entity_id == p_box.entity_id)
        else {
            continue;
        };

        let draw_x = p_box.rect.x + (p_box.rect.w - max_box_w) * 0.5;
        let draw_y = p_box.rect.y;
        let anchor_x = item.caption.screen_x * width;
        let anchor_y = item.caption.screen_y * height;
        let anchor_dx = anchor_x - (p_box.rect.x + p_box.rect.w * 0.5);
        let anchor_dy = anchor_y - (p_box.rect.y + p_box.rect.h);

        draw_overhead_styled(
            ctx,
            text,
            display,
            &item.layout,
            draw_x,
            draw_y,
            max_box_w,
            cfg.style,
            cfg.background_opacity,
            anchor_dx,
            anchor_dy,
            item.alpha,
            false,
            item.caption.entity_id,
        )?;
    }

    Ok(())
}

pub fn select_overhead_lines(source: &str, mode: ChannelDisplayMode) -> (&str, Option<&str>) {
    match mode {
        ChannelDisplayMode::Off => ("", None),
        ChannelDisplayMode::On => (source.trim(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_subtitle_size_scales_overhead_font() {
        let cfg = NpcOverheadConfig::default();
        let s = compute_overhead_font_px(1920.0, 1080.0, 1.0, NativeSubtitleSize::Small, &cfg, 1.0);
        let m =
            compute_overhead_font_px(1920.0, 1080.0, 1.0, NativeSubtitleSize::Medium, &cfg, 1.0);
        let l = compute_overhead_font_px(1920.0, 1080.0, 1.0, NativeSubtitleSize::Large, &cfg, 1.0);
        assert!(s < m && m < l);
        assert!((m - BASE_NATIVE_SUBTITLE_PX_1080P).abs() < 1e-4);
        assert!((l / m - 1.22).abs() < 1e-4);

        // 4K scales proportionally (2x)
        let m_4k =
            compute_overhead_font_px(3840.0, 2160.0, 1.0, NativeSubtitleSize::Medium, &cfg, 1.0);
        assert!((m_4k - m * 2.0).abs() < 1e-3);
    }

    #[test]
    fn overlap_solver_separates_colliding_speakers_and_avoids_reticle() {
        let inputs = vec![
            OverheadBoxInput {
                entity_id: 1,
                anchor_x: 960.0,
                anchor_y: 540.0, // Right on center reticle
                width: 220.0,
                height: 36.0,
                distance_m: 6.0,
            },
            OverheadBoxInput {
                entity_id: 2,
                anchor_x: 965.0,
                anchor_y: 535.0, // Collides with speaker 1
                width: 220.0,
                height: 36.0,
                distance_m: 9.0,
            },
        ];

        let placed = solve_overhead_layout(&inputs, 1920.0, 1080.0, 10.0);
        assert_eq!(placed.len(), 2);

        let r1 = placed[0].rect;
        let r2 = placed[1].rect;
        // Must not overlap each other
        assert!(!r1.intersects(&r2, 0.0));

        // Must not overlap center reticle
        let reticle = ScreenRect {
            x: 1920.0 * 0.44,
            y: 1080.0 * 0.45,
            w: 1920.0 * 0.12,
            h: 1080.0 * 0.10,
        };
        assert!(!r1.intersects(&reticle, 0.0));
        assert!(!r2.intersects(&reticle, 0.0));
    }

    #[test]
    fn clustered_speakers_use_free_space_below_the_top_edge_and_reticle() {
        for anchor_y in [60.0, 540.0, 840.0] {
            let inputs: Vec<_> = (1..=4)
                .map(|entity_id| OverheadBoxInput {
                    entity_id,
                    anchor_x: 960.0,
                    anchor_y,
                    width: 310.0,
                    height: 102.5,
                    distance_m: entity_id as f32,
                })
                .collect();
            let placed = solve_overhead_layout(&inputs, 1920.0, 1080.0, 10.0);
            assert_eq!(placed.len(), 4);
            let reticle = ScreenRect {
                x: 844.8,
                y: 486.0,
                w: 230.4,
                h: 108.0,
            };
            for (i, b) in placed.iter().enumerate() {
                assert!(b.rect.y >= 43.19 && b.rect.y + b.rect.h <= 842.41);
                assert!(!b.rect.intersects(&reticle, 0.0), "{placed:?}");
                for prev in &placed[..i] {
                    assert!(!b.rect.intersects(&prev.rect, 9.99), "{placed:?}");
                }
            }
        }
    }

    #[test]
    fn crowded_column_keeps_the_nearest_caption_clear() {
        let inputs = [2, 1].map(|entity_id| OverheadBoxInput {
            entity_id,
            anchor_x: 500.0,
            anchor_y: 540.0,
            width: 310.0,
            height: 405.0,
            distance_m: entity_id as f32,
        });
        let placed = solve_overhead_layout(&inputs, 1920.0, 1080.0, 10.0);
        assert_eq!(placed.len(), 1);
        assert_eq!(placed[0].entity_id, 1);
        assert_eq!(placed[0].rect.y, 135.0);
    }

    #[test]
    fn live_speaker_gets_the_last_slot_before_a_nearer_departing_speaker() {
        let mut animator = OverheadAnimator::default();
        let cfg = NpcOverheadConfig {
            max_simultaneous: 1,
            ..Default::default()
        };
        let mut cap = OverheadCaption {
            entity_id: 1,
            screen_x: 0.4,
            screen_y: 0.35,
            distance_m: 2.0,
            distance_scale: 1.0,
            alpha: 1.0,
            source: "Hello!".into(),
        };
        animator.step(std::slice::from_ref(&cap), &cfg, 0.2);
        cap.entity_id = 2;
        cap.distance_m = 6.0;
        animator.step(&[cap], &cfg, 0.016);
        let resolved = animator.resolved_captions();
        assert_eq!(resolved[0].entity_id, 2);
        assert_eq!(resolved[1].entity_id, 1);
        assert!(resolved[1].alpha > 0.0 && resolved[1].alpha < 1.0);
    }

    #[test]
    fn overlap_solver_respects_bottom_native_subtitle_band() {
        let inputs = vec![OverheadBoxInput {
            entity_id: 42,
            anchor_x: 960.0,
            anchor_y: 1020.0, // Inside bottom native subtitle area
            width: 240.0,
            height: 40.0,
            distance_m: 5.0,
        }];
        let placed = solve_overhead_layout(&inputs, 1920.0, 1080.0, 10.0);
        assert_eq!(placed.len(), 1);
        assert!(placed[0].rect.y + placed[0].rect.h <= 1080.0 * 0.78 + 0.5);
    }

    #[test]
    fn overhead_animator_fades_in_out_and_smooths_position() {
        let cfg = NpcOverheadConfig {
            fade_in_ms: 100,
            fade_out_ms: 200,
            ..Default::default()
        };
        let mut anim = OverheadAnimator::default();
        let t0 = Instant::now();
        let cap = OverheadCaption {
            entity_id: 7,
            screen_x: 0.40,
            screen_y: 0.35,
            distance_m: 6.0,
            distance_scale: 1.0,
            alpha: 1.0,
            source: "Hey!".to_string(),
        };

        // Halfway through fade-in (50ms / 100ms = 0.5)
        anim.step_at(std::slice::from_ref(&cap), &cfg, 0.05, t0);
        assert!(anim.is_animating());
        let resolved = anim.resolved_captions();
        assert_eq!(resolved.len(), 1);
        assert!((resolved[0].alpha - 0.5).abs() < 1e-4);

        // Complete fade-in
        let t1 = t0 + std::time::Duration::from_millis(60);
        anim.step_at(std::slice::from_ref(&cap), &cfg, 0.06, t1);
        let resolved = anim.resolved_captions();
        assert!((resolved[0].alpha - 1.0).abs() < 1e-4);
        assert!(!anim.is_animating());

        // Tiny < 1px wobble is strongly damped by the One Euro Filter
        let mut jitter = cap.clone();
        jitter.screen_x = 0.4002;
        let t2 = t1 + std::time::Duration::from_millis(16);
        anim.step_at(&[jitter], &cfg, 0.016, t2);
        let resolved = anim.resolved_captions();
        assert!((resolved[0].screen_x - 0.40).abs() < 0.0005);

        // Real movement keeps is_animating() active even after fade-in completed
        let mut moved = cap.clone();
        moved.screen_x = 0.42;
        let t3 = t2 + std::time::Duration::from_millis(16);
        anim.step_at(&[moved], &cfg, 0.016, t3);
        assert!(anim.is_animating());
        let resolved = anim.resolved_captions();
        assert!(
            resolved[0].screen_x > 0.402 && resolved[0].screen_x <= 0.43,
            "got {}",
            resolved[0].screen_x
        );

        // Large camera cut (>0.15) teleports immediately and resets velocity
        let mut cut = cap.clone();
        cut.screen_x = 0.75;
        let t4 = t3 + std::time::Duration::from_millis(16);
        anim.step_at(&[cut], &cfg, 0.016, t4);
        let resolved = anim.resolved_captions();
        assert!((resolved[0].screen_x - 0.75).abs() < 1e-5);

        // Speaker stops talking -> fades out smoothly then disappears
        let t5 = t4 + std::time::Duration::from_millis(100);
        anim.step_at(&[], &cfg, 0.10, t5);
        assert!(anim.is_animating());
        let resolved = anim.resolved_captions();
        assert_eq!(resolved.len(), 1);
        assert!((resolved[0].alpha - 0.5).abs() < 1e-4);

        let t6 = t5 + std::time::Duration::from_millis(120);
        anim.step_at(&[], &cfg, 0.12, t6);
        assert!(anim.resolved_captions().is_empty());
        assert!(!anim.is_animating());
    }

    #[test]
    fn overhead_animator_extrapolates_velocity_between_30hz_samples() {
        let cfg = NpcOverheadConfig::default();
        let mut anim = OverheadAnimator::default();
        let t0 = Instant::now();
        let mut cap = OverheadCaption {
            entity_id: 99,
            screen_x: 0.30,
            screen_y: 0.50,
            distance_m: 5.0,
            distance_scale: 1.0,
            alpha: 1.0,
            source: "Move".into(),
        };
        anim.step_at(std::slice::from_ref(&cap), &cfg, 0.007, t0);

        let t1 = t0 + std::time::Duration::from_millis(33);
        cap.screen_x = 0.333;
        anim.step_at(std::slice::from_ref(&cap), &cfg, 0.007, t1);

        for step in 1..=4 {
            let t = t1 + std::time::Duration::from_millis(7 * step);
            anim.step_at_sample(std::slice::from_ref(&cap), &cfg, 0.007, t, false);
        }
        let mid = anim.resolved_captions()[0].screen_x;
        assert!(mid > 0.32 && mid < 0.37, "mid={mid}");
    }

    #[test]
    fn balance_overhead_lines_eliminates_orphan_words() {
        let text = "Okay, so I dared him to stick it in the fryer, but he didn't have to do it.";
        let balanced = balance_overhead_lines(text, 46.0, |s| s.len() as f32);
        let lines: Vec<&str> = balanced.lines().collect();
        assert_eq!(lines.len(), 2, "got {lines:?}");
        assert!(lines[1].split_whitespace().count() >= 4, "got {lines:?}");
    }

    #[test]
    fn tail_offset_clamps_inside_pill_bottom_edge() {
        assert_eq!(clamp_tail_offset_x(200.0, 120.0, 12.0, 6.0), 40.0);
        assert_eq!(clamp_tail_offset_x(-200.0, 120.0, 12.0, 6.0), -40.0);
        assert_eq!(clamp_tail_offset_x(5.0, 120.0, 12.0, 6.0), 5.0);
    }

    #[test]
    fn side_by_side_speaker_nudges_horizontally_instead_of_jumping_into_sky() {
        // Mirrors Text Test.mp4 at 0:15 on 3438x1438 ultrawide:
        // guy's line widened slightly and brushes the woman's left edge.
        let inputs = [
            OverheadBoxInput {
                entity_id: 1,
                anchor_x: 1700.0,
                anchor_y: 560.0,
                width: 620.0,
                height: 50.0,
                distance_m: 6.0,
            },
            OverheadBoxInput {
                entity_id: 2,
                anchor_x: 2150.0,
                anchor_y: 560.0,
                width: 390.0,
                height: 85.0,
                distance_m: 9.0,
            },
        ];
        let gap = OverheadGap { x: 48.0, y: 24.0 };
        let placed = solve_overhead_layout_ex(&inputs, 3438.0, 1438.0, gap);
        assert_eq!(placed.len(), 2);
        let r1 = placed.iter().find(|b| b.entity_id == 1).unwrap().rect;
        let r2 = placed.iter().find(|b| b.entity_id == 2).unwrap().rect;
        // Horizontal gap must be respected.
        assert!(!r1.intersects_xy(&r2, gap.x - 0.1, gap.y - 0.1));
        // Woman's caption MUST stay at head height (y == anchor_y - height), NOT launched into the sky!
        assert!(
            (r2.y - (560.0 - 85.0)).abs() < 0.5,
            "expected head height {}, got y={}",
            560.0 - 85.0,
            r2.y
        );
        // Nudged rightward cleanly clear of speaker 1 + horizontal gap.
        assert!(r2.x >= r1.x + r1.w + gap.x - 0.5);
    }

    #[test]
    fn layout_offset_and_occlusion_alpha_glide_smoothly() {
        let cfg = NpcOverheadConfig::default();
        let mut anim = OverheadAnimator::default();
        let t0 = Instant::now();
        let cap = OverheadCaption {
            entity_id: 5,
            screen_x: 0.5,
            screen_y: 0.5,
            distance_m: 7.0,
            distance_scale: 1.0,
            alpha: 1.0,
            source: "Hello there".into(),
        };
        anim.step_at(std::slice::from_ref(&cap), &cfg, 0.25, t0);
        assert_eq!(anim.smooth_layout_offset(5, 0.0, 0.0, 0.016), (0.0, 0.0));

        // Layout shifts right by 60px -> glides partway instead of snapping
        let (gx, gy) = anim.smooth_layout_offset(5, 60.0, 0.0, 0.016);
        assert!(gx > 1.0 && gx < 60.0 && gy == 0.0, "gx={gx} gy={gy}");
        assert!(anim.is_animating());

        // Player steps in front -> alpha glides down smoothly toward 0.15
        let mut occluded = cap.clone();
        occluded.alpha = 0.15;
        let t1 = t0 + std::time::Duration::from_millis(16);
        anim.step_at(&[occluded], &cfg, 0.016, t1);
        let mid_alpha = anim.resolved_captions()[0].alpha;
        assert!(mid_alpha > 0.2 && mid_alpha < 0.99, "mid_alpha={mid_alpha}");
        assert!(anim.is_animating());
    }

    #[test]
    fn mist_radii_stay_inside_backdrop_margins() {
        for (w, h, px) in [
            (200.0, 34.0, 26.0),
            (500.0, 70.0, 26.0),
            (920.0, 140.0, 52.0),
        ] {
            let (rx, ry) = mist_radii(w, h, px);
            let (pad_x, pad_y, _) = overhead_backdrop_metrics(px, NpcCaptionStyle::Mist);
            let req_pad_x = (rx - w * 0.5).max(0.0).max(pad_x);
            let req_pad_y = (ry - h * 0.5).max(0.0).max(pad_y);
            assert!(w * 0.5 + req_pad_x >= rx);
            assert!(h * 0.5 + req_pad_y >= ry);
        }
    }
}
