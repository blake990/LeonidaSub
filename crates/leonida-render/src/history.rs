//! Concept 1 ("Brief Glass") live Ambient Dialogue History renderer.
//! Matches `docs/assets/dialogue-history-concept-1.png`:
//! - Plum-to-dusk-magenta translucent glass frame strictly inside the centered 16:9 HUD safe zone.
//! - Dark plum header bar with `AMBIENT BRIEF`, mint LIVE / rose PAUSED pill, and optional toast.
//! - 4-column Brief tabs (`ALL` | `STREET` | `RADIO` | `POLICE`) with white-to-transparent active sweep.
//! - Deeper plum inner conversation cards with inline bold colored `Speaker:` + crisp white dialogue.
//! - Slim 5px pink-to-gold scrollbar and dynamic Keyboard / PS5 footer glyphs.
//! - Clean Screenshot Mode hides header, tabs, scrollbar, and footer.

use crate::text::{solid_brush, TextAlign, TextEngine};
use crate::DisplayColorInfo;
use anyhow::Result;
use leonida_core::config::HistorySide;
use leonida_core::history::{HistoryGroupView, HistoryPanelView, HistoryTab};
use windows::core::Interface;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory, ID2D1PathGeometry, ID2D1RenderTarget,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1_SWEEP_DIRECTION_CLOCKWISE,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextLayout, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_RANGE,
};

const BG_PANEL_TOP: u32 = 0x321542;
const BG_PANEL_MID: u32 = 0x521E58;
const BG_PANEL_BOT: u32 = 0x3E1848;
const BG_HEADER: u32 = 0x180A22;
const BG_FOOTER: u32 = 0x160920;
const BG_CARD: u32 = 0x12071A;
const BG_CARD_LIVE: u32 = 0x14081E;

const BORDER_PANEL: u32 = 0xFFE0F6;
const BORDER_CARD: u32 = 0xFFDCF6;
const BORDER_CARD_LIVE: u32 = 0xF48FD8;
const RULE_HEADER: u32 = 0xFFDCF6;
const RULE_DIVIDER: u32 = 0xFFE6FA;

const TEXT_WHITE: u32 = 0xF6F3FA;
const TEXT_MUTED: u32 = 0xC6B0D4;
const TEXT_AGE: u32 = 0xB49AC4;
const TEXT_TAB_ACTIVE: u32 = 0x240F30;
const SHADOW_TEXT: u32 = 0x0D0514;

const ACCENT_MINT: u32 = 0x65D8B5;
const ACCENT_PINK: u32 = 0xF48FD8;
const ACCENT_ORCHID: u32 = 0xE879D0;
const ACCENT_GOLD: u32 = 0xF4C860;
const TAB_SWEEP_MID: u32 = 0xF4D2EE;

#[derive(Debug, Clone, Copy)]
pub struct PanelRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub base_scale: f32,
    pub ref_scale: f32,
    pub hud_left: f32,
    pub hud_right: f32,
}

/// Exact centered 16:9 HUD safe-zone formula from `docs/dialogue-history-plan.md` §1.2.
/// At 3440x1440 (`ui_scale = 1.0`), Right edge sits flush at `x = 2955` and Left at `x = 485`.
pub fn compute_panel_rect(
    width: f32,
    height: f32,
    ui_scale: f32,
    side: HistorySide,
    enlarged: bool,
) -> PanelRect {
    let base_scale = (height / 1080.0).max(0.5);
    let ref_scale = base_scale * ui_scale.clamp(0.5, 2.5);
    let hud_w = width.min(height * (16.0 / 9.0));
    let hud_left = (width - hud_w) * 0.5;
    let hud_right = hud_left + hud_w;
    let edge_inset = 33.75 * base_scale; // 45px at 1440p -> right edge at x = 2955 on 3440x1440

    let (panel_w, top, bottom) = if enlarged {
        let w = (720.0 * ref_scale).min(hud_w * 0.42);
        let t = (height * 0.105).max(114.0 * base_scale);
        let b = height - (height * 0.135).max(146.0 * base_scale);
        (w, t, b)
    } else {
        let w = (435.0 * ref_scale).min(hud_w * 0.25);
        let t = (height * 0.119).max(128.0 * base_scale);
        let b = height - (height * 0.1875).max(202.0 * base_scale);
        (w, t, b)
    };

    let x = match side {
        HistorySide::Right => (hud_right - edge_inset - panel_w).floor(),
        HistorySide::Left => (hud_left + edge_inset).ceil(),
    };
    let y = top.round();
    let w = panel_w.floor().max(120.0);
    let h = (bottom - top).round().max(140.0);

    PanelRect {
        x,
        y,
        w,
        h,
        base_scale,
        ref_scale,
        hud_left,
        hud_right,
    }
}

struct MeasuredUtterance {
    layout: IDWriteTextLayout,
    prefix_utf16_len: u32,
    speaker_color_hex: u32,
    height: f32,
}

struct MeasuredGroup<'a> {
    group: &'a HistoryGroupView,
    utterances: Vec<MeasuredUtterance>,
    card_h: f32,
}

fn measure_group<'a>(
    text: &TextEngine,
    group: &'a HistoryGroupView,
    card_w: f32,
    s: f32,
    text_scale: f32,
) -> Result<MeasuredGroup<'a>> {
    let pad_x = 12.0 * s;
    let header_h = 26.0 * s;
    let body_top_gap = 7.0 * s;
    let body_pad_bot = 10.0 * s;
    let line_gap = 5.5 * s;
    let inner_w = (card_w - pad_x * 2.0).max(40.0);
    let font_px = 13.8 * s * text_scale;

    let fmt = text.create_format(
        text.ui_family(),
        font_px,
        TextEngine::weight_normal(),
        false,
        TextAlign::Left,
        true,
        false,
    )?;

    let mut utterances = Vec::with_capacity(group.utterances.len());
    let mut total_lines_h = 0.0f32;
    for (i, u) in group.utterances.iter().enumerate() {
        let prefix = format!("{}:", u.speaker_label);
        let full = format!("{prefix} {}", u.text);
        let prefix_utf16_len = prefix.encode_utf16().count() as u32;
        let layout = text.create_layout(&full, &fmt, inner_w, font_px * 18.0)?;
        unsafe {
            let _ = layout.SetFontWeight(
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: prefix_utf16_len,
                },
            );
        }
        let (_, lh) = TextEngine::measure_layout(&layout);
        if i > 0 {
            total_lines_h += line_gap;
        }
        total_lines_h += lh;
        utterances.push(MeasuredUtterance {
            layout,
            prefix_utf16_len,
            speaker_color_hex: u.speaker_color_hex,
            height: lh,
        });
    }

    let card_h = header_h + body_top_gap + total_lines_h + body_pad_bot;
    Ok(MeasuredGroup {
        group,
        utterances,
        card_h,
    })
}

fn fill_outer_glass(
    ctx: &ID2D1DeviceContext,
    display: &DisplayColorInfo,
    rect: D2D_RECT_F,
    radius: f32,
    bg_op: f32,
) -> Result<()> {
    let rt: ID2D1RenderTarget = ctx.cast()?;
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    };

    // Subtle soft dark backing shadow kept strictly within horizontal panel bounds.
    let shadow_rect = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: rect.left + 2.0,
            top: rect.top + 3.0,
            right: rect.right - 2.0,
            bottom: rect.bottom + 4.0,
        },
        radiusX: radius,
        radiusY: radius,
    };
    let shadow_brush = solid_brush(ctx, display.hex(0x09020F, 0.24 * bg_op))?;
    unsafe { ctx.FillRoundedRectangle(&shadow_brush_rect(shadow_rect), &shadow_brush) };

    // 160deg plum-to-dusk-magenta linear gradient fill.
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: display.hex(BG_PANEL_TOP, 0.89 * bg_op),
        },
        D2D1_GRADIENT_STOP {
            position: 0.60,
            color: display.hex(BG_PANEL_MID, 0.87 * bg_op),
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: display.hex(BG_PANEL_BOT, 0.90 * bg_op),
        },
    ];
    let coll =
        unsafe { rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) }?;
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: D2D_POINT_2F {
            x: rect.left + w * 0.12,
            y: rect.top,
        },
        endPoint: D2D_POINT_2F {
            x: rect.left + w * 0.88,
            y: rect.top + h,
        },
    };
    let grad = unsafe { rt.CreateLinearGradientBrush(&props, None, &coll) }?;
    unsafe { ctx.FillRoundedRectangle(&rr, &grad) };
    Ok(())
}

#[inline]
fn shadow_brush_rect(r: D2D1_ROUNDED_RECT) -> D2D1_ROUNDED_RECT {
    r
}

fn fill_outer_border_and_sheen(
    ctx: &ID2D1DeviceContext,
    display: &DisplayColorInfo,
    rect: D2D_RECT_F,
    radius: f32,
    s: f32,
) -> Result<()> {
    // 1px soft pink-white border inset by 0.5px so pixels never bleed outside panel rect.
    let stroke_w = 1.0 * s.max(1.0);
    let half = stroke_w * 0.5;
    let inset_rect = D2D_RECT_F {
        left: rect.left + half,
        top: rect.top + half,
        right: rect.right - half,
        bottom: rect.bottom - half,
    };
    let rr = D2D1_ROUNDED_RECT {
        rect: inset_rect,
        radiusX: (radius - half).max(0.0),
        radiusY: (radius - half).max(0.0),
    };
    let border = solid_brush(ctx, display.hex(BORDER_PANEL, 0.22))?;
    unsafe { ctx.DrawRoundedRectangle(&rr, &border, stroke_w, None) };

    // Subtle top inner highlight line.
    let sheen = solid_brush(ctx, display.hex(0xFFFFFF, 0.08))?;
    unsafe {
        ctx.DrawLine(
            D2D_POINT_2F {
                x: rect.left + radius,
                y: rect.top + stroke_w,
            },
            D2D_POINT_2F {
                x: rect.right - radius,
                y: rect.top + stroke_w,
            },
            &sheen,
            1.0,
            None,
        );
    }
    Ok(())
}

fn build_top_rounded_rect(
    factory: &ID2D1Factory,
    rect: D2D_RECT_F,
    r: f32,
) -> Result<ID2D1PathGeometry> {
    let r = r.min((rect.right - rect.left) * 0.5).min(rect.bottom - rect.top);
    let geom = unsafe { factory.CreatePathGeometry() }?;
    let sink = unsafe { geom.Open() }?;
    unsafe {
        sink.BeginFigure(
            D2D_POINT_2F {
                x: rect.left,
                y: rect.bottom,
            },
            D2D1_FIGURE_BEGIN_FILLED,
        );
        sink.AddLine(D2D_POINT_2F {
            x: rect.left,
            y: rect.top + r,
        });
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: D2D_POINT_2F {
                x: rect.left + r,
                y: rect.top,
            },
            size: D2D_SIZE_F {
                width: r,
                height: r,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        sink.AddLine(D2D_POINT_2F {
            x: rect.right - r,
            y: rect.top,
        });
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: D2D_POINT_2F {
                x: rect.right,
                y: rect.top + r,
            },
            size: D2D_SIZE_F {
                width: r,
                height: r,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        sink.AddLine(D2D_POINT_2F {
            x: rect.right,
            y: rect.bottom,
        });
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
    }
    Ok(geom)
}

fn build_bottom_rounded_rect(
    factory: &ID2D1Factory,
    rect: D2D_RECT_F,
    r: f32,
) -> Result<ID2D1PathGeometry> {
    let r = r.min((rect.right - rect.left) * 0.5).min(rect.bottom - rect.top);
    let geom = unsafe { factory.CreatePathGeometry() }?;
    let sink = unsafe { geom.Open() }?;
    unsafe {
        sink.BeginFigure(
            D2D_POINT_2F {
                x: rect.left,
                y: rect.top,
            },
            D2D1_FIGURE_BEGIN_FILLED,
        );
        sink.AddLine(D2D_POINT_2F {
            x: rect.right,
            y: rect.top,
        });
        sink.AddLine(D2D_POINT_2F {
            x: rect.right,
            y: rect.bottom - r,
        });
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: D2D_POINT_2F {
                x: rect.right - r,
                y: rect.bottom,
            },
            size: D2D_SIZE_F {
                width: r,
                height: r,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        sink.AddLine(D2D_POINT_2F {
            x: rect.left + r,
            y: rect.bottom,
        });
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: D2D_POINT_2F {
                x: rect.left,
                y: rect.bottom - r,
            },
            size: D2D_SIZE_F {
                width: r,
                height: r,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
    }
    Ok(geom)
}

#[allow(clippy::too_many_arguments)]
fn draw_conversation_card(
    ctx: &ID2D1DeviceContext,
    text: &TextEngine,
    display: &DisplayColorInfo,
    mg: &MeasuredGroup<'_>,
    x: f32,
    y: f32,
    w: f32,
    s: f32,
    text_scale: f32,
    clean_mode: bool,
) -> Result<()> {
    let radius = 8.0 * s;
    let rect = D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + mg.card_h,
    };
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    };
    let is_live = mg.group.is_live;
    let fill_col = if is_live {
        display.hex(BG_CARD_LIVE, 0.56)
    } else {
        display.hex(BG_CARD, 0.46)
    };
    let border_col = if is_live {
        display.hex(BORDER_CARD_LIVE, 0.28)
    } else {
        display.hex(BORDER_CARD, 0.12)
    };
    let fill_brush = solid_brush(ctx, fill_col)?;
    let border_brush = solid_brush(ctx, border_col)?;
    unsafe {
        ctx.FillRoundedRectangle(&rr, &fill_brush);
        ctx.DrawRoundedRectangle(&rr, &border_brush, 1.0, None);
    }

    // Header row inside card.
    let pad_x = 12.0 * s;
    let header_h = 26.0 * s;
    let header_fmt = text.create_format(
        text.ui_family(),
        10.2 * s * text_scale,
        TextEngine::weight_semibold(),
        false,
        TextAlign::Left,
        false,
        false,
    )?;
    TextEngine::center_paragraph(&header_fmt);
    let _ = text.draw_text_rect(
        ctx,
        &mg.group.header_left,
        &header_fmt,
        D2D_RECT_F {
            left: x + pad_x,
            top: y + 1.0 * s,
            right: x + w * 0.65,
            bottom: y + header_h,
        },
        display.hex(TEXT_MUTED, 0.88),
    );

    let right_fmt = text.create_format(
        text.ui_family(),
        10.0 * s * text_scale,
        if is_live {
            TextEngine::weight_semibold()
        } else {
            TextEngine::weight_normal()
        },
        false,
        TextAlign::Right,
        false,
        false,
    )?;
    TextEngine::center_paragraph(&right_fmt);
    let right_color = if is_live { ACCENT_MINT } else { TEXT_AGE };
    let right_label = if is_live && !clean_mode {
        "LIVE"
    } else {
        mg.group.header_right.as_str()
    };
    let _ = text.draw_text_rect(
        ctx,
        right_label,
        &right_fmt,
        D2D_RECT_F {
            left: x + w * 0.55,
            top: y + 1.0 * s,
            right: x + w - pad_x,
            bottom: y + header_h,
        },
        display.hex(right_color, if is_live { 0.98 } else { 0.85 }),
    );
    if is_live && !clean_mode {
        let dot_r = 2.6 * s;
        let dot_x = x + w - pad_x - 29.0 * s * text_scale;
        let dot_y = y + header_h * 0.5 + 0.5 * s;
        let dot_brush = solid_brush(ctx, display.hex(ACCENT_MINT, 0.98))?;
        unsafe {
            ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: dot_x, y: dot_y },
                    radiusX: dot_r,
                    radiusY: dot_r,
                },
                &dot_brush,
            );
        }
    }

    // Subtle horizontal divider under card header.
    let div_brush = solid_brush(ctx, display.hex(RULE_DIVIDER, 0.11))?;
    unsafe {
        ctx.DrawLine(
            D2D_POINT_2F {
                x: x + pad_x,
                y: y + header_h,
            },
            D2D_POINT_2F {
                x: x + w - pad_x,
                y: y + header_h,
            },
            &div_brush,
            1.0,
            None,
        );
    }

    // Inline Brief utterance rows: drop shadow first (before SetDrawingEffect), then colored Speaker: + white text.
    let line_gap = 5.5 * s;
    let mut cy = y + header_h + 7.0 * s;
    let shadow_brush = solid_brush(ctx, display.hex(SHADOW_TEXT, 0.78))?;
    let white_brush = solid_brush(ctx, display.hex(TEXT_WHITE, 0.98))?;

    for u in &mg.utterances {
        let pt = D2D_POINT_2F {
            x: (x + pad_x).round(),
            y: cy.round(),
        };
        unsafe {
            ctx.DrawTextLayout(
                D2D_POINT_2F {
                    x: pt.x + 1.0,
                    y: pt.y + 1.0,
                },
                &u.layout,
                &shadow_brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
            let speaker_brush = solid_brush(ctx, display.hex(u.speaker_color_hex, 1.0))?;
            let _ = u.layout.SetDrawingEffect(
                &speaker_brush,
                DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: u.prefix_utf16_len,
                },
            );
            ctx.DrawTextLayout(
                pt,
                &u.layout,
                &white_brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
        cy += u.height + line_gap;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_pill_badge(
    ctx: &ID2D1DeviceContext,
    text: &TextEngine,
    display: &DisplayColorInfo,
    label: &str,
    right_x: f32,
    cy: f32,
    color_hex: u32,
    with_dot: bool,
    s: f32,
) -> Result<f32> {
    let font_px = 10.5 * s;
    let pill_h = 20.0 * s;
    let char_w = 6.2 * s;
    let dot_space = if with_dot { 12.0 * s } else { 0.0 };
    let pill_w = (label.chars().count() as f32 * char_w + 18.0 * s + dot_space).max(52.0 * s);
    let left_x = right_x - pill_w;
    let rect = D2D_RECT_F {
        left: left_x,
        top: cy - pill_h * 0.5,
        right: right_x,
        bottom: cy + pill_h * 0.5,
    };
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: pill_h * 0.5,
        radiusY: pill_h * 0.5,
    };
    let fill = solid_brush(ctx, display.hex(color_hex, 0.16))?;
    let stroke = solid_brush(ctx, display.hex(color_hex, 0.45))?;
    unsafe {
        ctx.FillRoundedRectangle(&rr, &fill);
        ctx.DrawRoundedRectangle(&rr, &stroke, 1.0, None);
    }
    if with_dot {
        let dot_brush = solid_brush(ctx, display.hex(color_hex, 1.0))?;
        unsafe {
            ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        x: left_x + 10.5 * s,
                        y: cy,
                    },
                    radiusX: 2.8 * s,
                    radiusY: 2.8 * s,
                },
                &dot_brush,
            );
        }
    }
    let fmt = text.create_format(
        text.ui_family(),
        font_px,
        TextEngine::weight_semibold(),
        false,
        TextAlign::Center,
        false,
        false,
    )?;
    TextEngine::center_paragraph(&fmt);
    let text_left = if with_dot { left_x + 10.0 * s } else { left_x };
    let _ = text.draw_text_rect(
        ctx,
        label,
        &fmt,
        D2D_RECT_F {
            left: text_left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        },
        display.hex(color_hex, 0.98),
    );
    Ok(left_x)
}

#[allow(clippy::too_many_arguments)]
fn draw_header_and_tabs(
    ctx: &ID2D1DeviceContext,
    factory: &ID2D1Factory,
    text: &TextEngine,
    display: &DisplayColorInfo,
    view: &HistoryPanelView,
    pr: PanelRect,
    radius: f32,
    header_h: f32,
    bg_op: f32,
) -> Result<()> {
    let s = pr.ref_scale;
    let header_rect = D2D_RECT_F {
        left: pr.x,
        top: pr.y,
        right: pr.x + pr.w,
        bottom: pr.y + header_h,
    };
    let geom = build_top_rounded_rect(factory, header_rect, radius)?;
    let hdr_brush = solid_brush(ctx, display.hex(BG_HEADER, 0.82 * bg_op))?;
    unsafe { ctx.FillGeometry(&geom, &hdr_brush, None) };

    // Bottom hairline rule under header + tabs.
    let rule_brush = solid_brush(ctx, display.hex(RULE_HEADER, 0.14))?;
    unsafe {
        ctx.DrawLine(
            D2D_POINT_2F {
                x: pr.x,
                y: header_rect.bottom,
            },
            D2D_POINT_2F {
                x: pr.x + pr.w,
                y: header_rect.bottom,
            },
            &rule_brush,
            1.0,
            None,
        );
    }

    let pad_x = 16.0 * s;
    let title_row_h = 40.0 * s;
    let title_cy = pr.y + title_row_h * 0.5 + 2.0 * s;
    let title_fmt = text.create_format(
        text.ui_family(),
        16.5 * s,
        TextEngine::weight_semibold(),
        false,
        TextAlign::Left,
        false,
        false,
    )?;
    TextEngine::center_paragraph(&title_fmt);
    let _ = text.draw_text_rect(
        ctx,
        "AMBIENT BRIEF",
        &title_fmt,
        D2D_RECT_F {
            left: pr.x + pad_x,
            top: pr.y + 4.0 * s,
            right: pr.x + pr.w * 0.65,
            bottom: pr.y + title_row_h,
        },
        display.hex(TEXT_WHITE, 0.98),
    );

    // Live / Paused status pill on the right.
    let badge_label = if view.auto_follow {
        "LIVE".to_owned()
    } else if view.unseen_while_scrolled > 0 {
        format!("PAUSED · +{}", view.unseen_while_scrolled)
    } else {
        "PAUSED".to_owned()
    };
    let badge_color = if view.auto_follow {
        ACCENT_MINT
    } else {
        ACCENT_PINK
    };
    let badge_left = draw_pill_badge(
        ctx,
        text,
        display,
        &badge_label,
        pr.x + pr.w - pad_x,
        title_cy,
        badge_color,
        view.auto_follow,
        s,
    )?;

    if let Some(ref toast) = view.toast {
        let _ = draw_pill_badge(
            ctx,
            text,
            display,
            toast,
            badge_left - 8.0 * s,
            title_cy,
            ACCENT_GOLD,
            false,
            s,
        )?;
    }

    // 4-column Brief-style tabs (`ALL` | `STREET` | `RADIO` | `POLICE`).
    let tab_top = pr.y + title_row_h + 4.0 * s;
    let tab_h = 28.0 * s;
    let tabs_x = pr.x + pad_x;
    let tabs_w = pr.w - pad_x * 2.0;
    let col_w = tabs_w / 4.0;
    let rt: ID2D1RenderTarget = ctx.cast()?;

    for (i, tab) in HistoryTab::ALL.iter().enumerate() {
        let tx = tabs_x + col_w * i as f32;
        let tab_rect = D2D_RECT_F {
            left: tx,
            top: tab_top,
            right: tx + col_w,
            bottom: tab_top + tab_h,
        };
        let active = *tab == view.active_tab;
        if active {
            // GTA 6 Brief white-to-transparent sweep highlight.
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: display.hex(0xFFFFFF, 0.96),
                },
                D2D1_GRADIENT_STOP {
                    position: 0.52,
                    color: display.hex(TAB_SWEEP_MID, 0.72),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: display.hex(ACCENT_ORCHID, 0.16),
                },
            ];
            let coll = unsafe {
                rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            }?;
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: tab_rect.left,
                    y: tab_rect.top,
                },
                endPoint: D2D_POINT_2F {
                    x: tab_rect.right,
                    y: tab_rect.top,
                },
            };
            let sweep = unsafe { rt.CreateLinearGradientBrush(&props, None, &coll) }?;
            unsafe { ctx.FillRectangle(&tab_rect, &sweep) };

            let edge = solid_brush(ctx, display.hex(ACCENT_PINK, 1.0))?;
            unsafe {
                ctx.FillRectangle(
                    &D2D_RECT_F {
                        left: tab_rect.left,
                        top: tab_rect.bottom - 2.0 * s,
                        right: tab_rect.right,
                        bottom: tab_rect.bottom,
                    },
                    &edge,
                );
            }
        } else {
            let line = solid_brush(ctx, display.hex(RULE_HEADER, 0.12))?;
            unsafe {
                ctx.FillRectangle(
                    &D2D_RECT_F {
                        left: tab_rect.left,
                        top: tab_rect.bottom - 1.0,
                        right: tab_rect.right,
                        bottom: tab_rect.bottom,
                    },
                    &line,
                );
            }
        }

        let t_fmt = text.create_format(
            text.ui_family(),
            11.0 * s,
            if active {
                TextEngine::weight_semibold()
            } else {
                TextEngine::weight_medium()
            },
            false,
            TextAlign::Center,
            false,
            false,
        )?;
        TextEngine::center_paragraph(&t_fmt);
        let _ = text.draw_text_rect(
            ctx,
            tab.label(),
            &t_fmt,
            tab_rect,
            if active {
                display.hex(TEXT_TAB_ACTIVE, 1.0)
            } else {
                display.hex(TEXT_MUTED, 0.80)
            },
        );
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_scrollbar(
    ctx: &ID2D1DeviceContext,
    display: &DisplayColorInfo,
    view: &HistoryPanelView,
    x: f32,
    top: f32,
    height: f32,
    s: f32,
) -> Result<()> {
    if !view.can_scroll || height <= 20.0 * s || view.total_filtered_entries == 0 {
        return Ok(());
    }
    let track_w = 5.0 * s;
    let track_rect = D2D_RECT_F {
        left: x,
        top,
        right: x + track_w,
        bottom: top + height,
    };
    let track_rr = D2D1_ROUNDED_RECT {
        rect: track_rect,
        radiusX: track_w * 0.5,
        radiusY: track_w * 0.5,
    };
    let track_brush = solid_brush(ctx, display.hex(BORDER_PANEL, 0.08))?;
    unsafe { ctx.FillRoundedRectangle(&track_rr, &track_brush) };

    let total = view.total_filtered_entries as f32;
    let visible = (view.visible_end_entry.saturating_sub(view.visible_start_entry)).max(1) as f32;
    let thumb_h = (height * (visible / total)).clamp(24.0 * s, height);
    let max_start = (total - visible).max(1.0);
    let frac = (view.visible_start_entry as f32 / max_start).clamp(0.0, 1.0);
    let thumb_y = top + (height - thumb_h) * frac;

    let rt: ID2D1RenderTarget = ctx.cast()?;
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: display.hex(ACCENT_PINK, 0.72),
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: display.hex(ACCENT_GOLD, 0.72),
        },
    ];
    let coll =
        unsafe { rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) }?;
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: D2D_POINT_2F { x, y: thumb_y },
        endPoint: D2D_POINT_2F {
            x,
            y: thumb_y + thumb_h,
        },
    };
    let grad = unsafe { rt.CreateLinearGradientBrush(&props, None, &coll) }?;
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x,
                    top: thumb_y,
                    right: x + track_w,
                    bottom: thumb_y + thumb_h,
                },
                radiusX: track_w * 0.5,
                radiusY: track_w * 0.5,
            },
            &grad,
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_footer(
    ctx: &ID2D1DeviceContext,
    factory: &ID2D1Factory,
    text: &TextEngine,
    display: &DisplayColorInfo,
    view: &HistoryPanelView,
    pr: PanelRect,
    radius: f32,
    footer_h: f32,
    bg_op: f32,
) -> Result<()> {
    let s = pr.ref_scale;
    let rect = D2D_RECT_F {
        left: pr.x,
        top: pr.y + pr.h - footer_h,
        right: pr.x + pr.w,
        bottom: pr.y + pr.h,
    };
    let geom = build_bottom_rounded_rect(factory, rect, radius)?;
    let bg = solid_brush(ctx, display.hex(BG_FOOTER, 0.86 * bg_op))?;
    unsafe { ctx.FillGeometry(&geom, &bg, None) };

    let rule = solid_brush(ctx, display.hex(RULE_HEADER, 0.12))?;
    unsafe {
        ctx.DrawLine(
            D2D_POINT_2F {
                x: rect.left,
                y: rect.top,
            },
            D2D_POINT_2F {
                x: rect.right,
                y: rect.top,
            },
            &rule,
            1.0,
            None,
        );
    }

    let items: [(&str, &str); 6] = if view.using_controller {
        [
            ("○", "Close"),
            ("↕", "Scroll"),
            ("L1/R1", "Tab"),
            ("L3", "Size"),
            ("□", "Clean"),
            ("△", "Copy"),
        ]
    } else {
        [
            (view.close_key.as_str(), "Close"),
            ("↑↓", "Scroll"),
            ("Q/E", "Tab"),
            ("/", "Size"),
            ("Tab", "Clean"),
            ("C", "Copy"),
        ]
    };

    let pad_x = 12.0 * s;
    let usable_w = (pr.w - pad_x * 2.0).max(120.0);
    let slot_w = usable_w / items.len() as f32;
    let cy = rect.top + footer_h * 0.5;
    let key_font = text.create_format(
        text.ui_family(),
        9.6 * s,
        TextEngine::weight_semibold(),
        false,
        TextAlign::Center,
        false,
        false,
    )?;
    TextEngine::center_paragraph(&key_font);
    let lbl_font = text.create_format(
        text.ui_family(),
        9.8 * s,
        TextEngine::weight_normal(),
        false,
        TextAlign::Left,
        false,
        false,
    )?;
    TextEngine::center_paragraph(&lbl_font);

    let keycap_bg = solid_brush(ctx, display.hex(0x2E153D, 0.90))?;
    let keycap_border = solid_brush(ctx, display.hex(BORDER_PANEL, 0.24))?;

    for (i, (key, label)) in items.iter().enumerate() {
        let sx = pr.x + pad_x + slot_w * i as f32;
        let kw = (key.chars().count() as f32 * 6.0 * s + 9.0 * s)
            .clamp(18.0 * s, (slot_w * 0.52).max(18.0 * s));
        let kh = 16.5 * s;
        let kr = D2D_RECT_F {
            left: sx,
            top: cy - kh * 0.5,
            right: sx + kw,
            bottom: cy + kh * 0.5,
        };
        unsafe {
            let rr = D2D1_ROUNDED_RECT {
                rect: kr,
                radiusX: 3.5 * s,
                radiusY: 3.5 * s,
            };
            ctx.FillRoundedRectangle(&rr, &keycap_bg);
            ctx.DrawRoundedRectangle(&rr, &keycap_border, 1.0, None);
        }
        let _ = text.draw_text_rect(ctx, key, &key_font, kr, display.hex(TEXT_WHITE, 0.95));
        let _ = text.draw_text_rect(
            ctx,
            label,
            &lbl_font,
            D2D_RECT_F {
                left: sx + kw + 4.0 * s,
                top: rect.top,
                right: sx + slot_w,
                bottom: rect.bottom,
            },
            display.hex(TEXT_MUTED, 0.90),
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw(
    ctx: &ID2D1DeviceContext,
    text: &TextEngine,
    display: &DisplayColorInfo,
    view: &HistoryPanelView,
    width: f32,
    height: f32,
    ui_scale: f32,
    background_opacity: f32,
) -> Result<()> {
    if width <= 0.0 || height <= 0.0 {
        return Ok(());
    }
    let bg_op = background_opacity.clamp(0.15, 1.0);
    let mut pr = compute_panel_rect(width, height, ui_scale, view.side, view.enlarged);
    let s = pr.ref_scale;
    let radius = 12.0 * s;
    let text_scale = if view.enlarged { 1.08 } else { 1.0 };
    let pad_x = 12.0 * s;
    let card_gap = 9.0 * s;
    let scrollbar_gutter = if view.clean_mode || !view.can_scroll {
        0.0
    } else {
        11.0 * s
    };
    let card_w = (pr.w - pad_x * 2.0 - scrollbar_gutter).max(80.0);

    // Pre-measure groups so Clean mode can shrink-wrap and Normal mode can anchor bottom-up.
    let mut measured = Vec::with_capacity(view.groups.len());
    for g in &view.groups {
        if !g.utterances.is_empty() {
            measured.push(measure_group(text, g, card_w, s, text_scale)?);
        }
    }

    if view.clean_mode {
        // Clean Screenshot Mode: hide header, tabs, scrollbar, footer; shrink-wrap plum glass frame.
        let inner_pad_y = 12.0 * s;
        let max_cards_h = (pr.h - inner_pad_y * 2.0).max(40.0);
        let mut kept = Vec::new();
        let mut sum_h = 0.0f32;
        for mg in measured.iter().rev() {
            let add = mg.card_h + if kept.is_empty() { 0.0 } else { card_gap };
            if !kept.is_empty() && sum_h + add > max_cards_h {
                break;
            }
            sum_h += add;
            kept.push(mg);
        }
        kept.reverse();

        let wrapped_h = (sum_h + inner_pad_y * 2.0)
            .clamp(72.0 * s, pr.h)
            .round();
        // Center vertically inside the 16:9 safe zone bounds just like Concept 1 mockup.
        pr.y = (pr.y + (pr.h - wrapped_h) * 0.5).round();
        pr.h = wrapped_h;

        let panel_rect = D2D_RECT_F {
            left: pr.x,
            top: pr.y,
            right: pr.x + pr.w,
            bottom: pr.y + pr.h,
        };
        fill_outer_glass(ctx, display, panel_rect, radius, bg_op)?;

        unsafe {
            ctx.PushAxisAlignedClip(&panel_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        let mut cy = pr.y + inner_pad_y;
        for mg in &kept {
            draw_conversation_card(
                ctx,
                text,
                display,
                mg,
                pr.x + pad_x,
                cy,
                card_w,
                s,
                text_scale,
                true,
            )?;
            cy += mg.card_h + card_gap;
        }
        unsafe {
            ctx.PopAxisAlignedClip();
        }
        fill_outer_border_and_sheen(ctx, display, panel_rect, radius, s)?;
        return Ok(());
    }

    let factory = unsafe { ctx.GetFactory() }?;
    let panel_rect = D2D_RECT_F {
        left: pr.x,
        top: pr.y,
        right: pr.x + pr.w,
        bottom: pr.y + pr.h,
    };
    let header_h = 80.0 * s;
    let footer_h = 34.0 * s;
    let body_top = pr.y + header_h + 10.0 * s;
    let body_bottom = pr.y + pr.h - footer_h - 10.0 * s;
    let body_h = (body_bottom - body_top).max(24.0);

    fill_outer_glass(ctx, display, panel_rect, radius, bg_op)?;
    draw_header_and_tabs(ctx, &factory, text, display, view, pr, radius, header_h, bg_op)?;

    let body_clip = D2D_RECT_F {
        left: pr.x + 2.0,
        top: pr.y + header_h + 1.0,
        right: pr.x + pr.w - 2.0,
        bottom: pr.y + pr.h - footer_h - 1.0,
    };
    unsafe {
        ctx.PushAxisAlignedClip(&body_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }

    if measured.is_empty() {
        let empty_fmt = text.create_format(
            text.ui_family(),
            13.0 * s,
            TextEngine::weight_normal(),
            false,
            TextAlign::Center,
            true,
            false,
        )?;
        TextEngine::center_paragraph(&empty_fmt);
        let _ = text.draw_text_rect(
            ctx,
            "No dialogue recorded yet.\nNearby street, radio, and police lines appear here.",
            &empty_fmt,
            D2D_RECT_F {
                left: pr.x + pad_x * 1.5,
                top: body_top,
                right: pr.x + pr.w - pad_x * 1.5,
                bottom: body_bottom,
            },
            display.hex(TEXT_MUTED, 0.72),
        );
    } else {
        // Anchor conversation cards bottom-up so the newest lines sit cleanly above the footer.
        let mut cy = body_bottom;
        let mut visible_rev = Vec::new();
        for mg in measured.iter().rev() {
            let next_y = cy - mg.card_h;
            visible_rev.push((next_y, mg));
            cy = next_y - card_gap;
            if cy < body_top - 40.0 * s {
                break;
            }
        }
        for (card_y, mg) in visible_rev.into_iter().rev() {
            draw_conversation_card(
                ctx,
                text,
                display,
                mg,
                pr.x + pad_x,
                card_y,
                card_w,
                s,
                text_scale,
                false,
            )?;
        }
    }

    if view.can_scroll {
        draw_scrollbar(
            ctx,
            display,
            view,
            pr.x + pr.w - 9.0 * s,
            body_top,
            body_h,
            s,
        )?;
    }

    unsafe {
        ctx.PopAxisAlignedClip();
    }

    draw_footer(ctx, &factory, text, display, view, pr, radius, footer_h, bg_op)?;
    fill_outer_border_and_sheen(ctx, display, panel_rect, radius, s)?;
    Ok(())
}
