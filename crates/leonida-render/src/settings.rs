//! Concept 3 ("Neon Sunset Blade") settings menu renderer.
//! Frosted dark-glass split panel with a whisper-thin coral-to-violet top hairline,
//! minimalist row icons, inline switches/sliders/selectors, live preview using the
//! user's cleaned scene image, plain-English row descriptions, and dynamic
//! Keyboard / PlayStation footer glyphs.

use crate::overhead::{draw_overhead_styled, OverheadLayout};
use crate::text::{solid_brush, TextAlign, TextEngine};
use crate::DisplayColorInfo;
use anyhow::Result;
use leonida_core::panel::{PanelView, RowIcon};
use std::sync::OnceLock;
use windows::core::Interface;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1DeviceContext, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_GAMMA_2_2, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};

const PREVIEW_BG_JPG: &[u8] = include_bytes!("../assets/preview_bg.jpg");

const WIDTH: f32 = 1040.0;
const PAD_X: f32 = 34.0;
const HEADER_H: f32 = 118.0;
const ROW_H: f32 = 52.0;
const FOOTER_H: f32 = 64.0;
const LEFT_COL_W: f32 = 556.0;
const COL_GAP: f32 = 28.0;
const RIGHT_COL_W: f32 = WIDTH - PAD_X * 2.0 - LEFT_COL_W - COL_GAP;

const BG_PANEL: u32 = 0x121218;
const BG_CARD: u32 = 0x0B0C11;
const BG_KEYCAP: u32 = 0x22252F;
const WHITE: u32 = 0xF5F6FA;
const TEXT_DIM: u32 = 0xD2D5DF;
const MUTED: u32 = 0x9096A6;
const RULE: u32 = 0xFFFFFF;
const CORAL: u32 = 0xFF7A66;
const ROSE: u32 = 0xE06C9F;
const VIOLET: u32 = 0x8F75E6;
const SUCCESS: u32 = 0x62D99B;
const WARNING: u32 = 0xFFB36B;

static PREVIEW_PIXELS: OnceLock<Option<(u32, u32, Vec<u8>)>> = OnceLock::new();

fn decode_preview_bg() -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(PREVIEW_BG_JPG).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                windows::Win32::Graphics::Imaging::WICBitmapDitherTypeNone,
                None,
                0.0,
                windows::Win32::Graphics::Imaging::WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let mut w = 0u32;
        let mut h = 0u32;
        converter.GetSize(&mut w, &mut h).ok()?;
        let stride = w.checked_mul(4)?;
        let mut buf = vec![0u8; (stride as usize).checked_mul(h as usize)?];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut buf)
            .ok()?;
        Some((w, h, buf))
    }
}

fn create_preview_bitmap(ctx: &ID2D1DeviceContext) -> Option<ID2D1Bitmap> {
    let (w, h, pixels) = PREVIEW_PIXELS.get_or_init(decode_preview_bg).as_ref()?;
    let rt: ID2D1RenderTarget = ctx.cast().ok()?;
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let size = windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U {
        width: *w,
        height: *h,
    };
    unsafe {
        rt.CreateBitmap(size, Some(pixels.as_ptr().cast()), w * 4, &props)
            .ok()
    }
}

struct Canvas<'a> {
    ctx: &'a ID2D1DeviceContext,
    text: &'a TextEngine,
    display: &'a DisplayColorInfo,
    scale: f32,
    x: f32,
    y: f32,
}

impl Canvas<'_> {
    fn r(&self, [x, y, w, h]: [f32; 4]) -> D2D_RECT_F {
        let s = self.scale;
        D2D_RECT_F {
            left: self.x + x * s,
            top: self.y + y * s,
            right: self.x + (x + w) * s,
            bottom: self.y + (y + h) * s,
        }
    }

    fn fill(&self, rect: [f32; 4], corner: f32, color: u32, opacity: f32) -> Result<()> {
        let s = self.scale;
        let rr = D2D1_ROUNDED_RECT {
            rect: self.r(rect),
            radiusX: corner * s,
            radiusY: corner * s,
        };
        let brush = solid_brush(self.ctx, self.display.hex(color, opacity))?;
        unsafe { self.ctx.FillRoundedRectangle(&rr, &brush) };
        Ok(())
    }

    fn stroke(
        &self,
        rect: [f32; 4],
        corner: f32,
        color: u32,
        opacity: f32,
        width: f32,
    ) -> Result<()> {
        let s = self.scale;
        let rr = D2D1_ROUNDED_RECT {
            rect: self.r(rect),
            radiusX: corner * s,
            radiusY: corner * s,
        };
        let brush = solid_brush(self.ctx, self.display.hex(color, opacity))?;
        unsafe { self.ctx.DrawRoundedRectangle(&rr, &brush, width * s, None) };
        Ok(())
    }

    fn pt(&self, x: f32, y: f32) -> D2D_POINT_2F {
        D2D_POINT_2F {
            x: self.x + x * self.scale,
            y: self.y + y * self.scale,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn line_segment(
        &self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        color: u32,
        a: f32,
        w: f32,
    ) -> Result<()> {
        let brush = solid_brush(self.ctx, self.display.hex(color, a))?;
        unsafe {
            self.ctx.DrawLine(
                self.pt(x0, y0),
                self.pt(x1, y1),
                &brush,
                w * self.scale,
                None,
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn circle(
        &self,
        cx: f32,
        cy: f32,
        r: f32,
        color: u32,
        a: f32,
        fill: bool,
        w: f32,
    ) -> Result<()> {
        let brush = solid_brush(self.ctx, self.display.hex(color, a))?;
        let ell = D2D1_ELLIPSE {
            point: self.pt(cx, cy),
            radiusX: r * self.scale,
            radiusY: r * self.scale,
        };
        unsafe {
            if fill {
                self.ctx.FillEllipse(&ell, &brush);
            } else {
                self.ctx.DrawEllipse(&ell, &brush, w * self.scale, None);
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn text_single(
        &self,
        value: &str,
        [x, y, w]: [f32; 3],
        size: f32,
        align: TextAlign,
        color: u32,
        opacity: f32,
        bold: bool,
    ) -> Result<()> {
        let s = self.scale;
        let fmt = self.text.create_format(
            self.text.ui_family(),
            size * s,
            if bold {
                TextEngine::weight_semibold()
            } else {
                TextEngine::weight_medium()
            },
            false,
            TextAlign::Left,
            false,
            false,
        )?;
        let layout = self
            .text
            .create_layout(value, &fmt, w * s, 2.0 * size * s)?;
        let (tw, th) = TextEngine::measure_layout(&layout);
        let offset = match align {
            TextAlign::Left => 0.0,
            TextAlign::Right => w * s - tw,
            TextAlign::Center => (w * s - tw) * 0.5,
        };
        let brush = solid_brush(self.ctx, self.display.hex(color, opacity))?;
        unsafe {
            self.ctx.DrawTextLayout(
                D2D_POINT_2F {
                    x: (self.x + x * s + offset).round(),
                    y: (self.y + y * s - th * 0.5).round(),
                },
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
        Ok(())
    }

    fn text_wrapped(
        &self,
        value: &str,
        [x, y, w, h]: [f32; 4],
        size: f32,
        color: u32,
        opacity: f32,
    ) -> Result<()> {
        let s = self.scale;
        let fmt = self.text.create_format(
            self.text.ui_family(),
            size * s,
            TextEngine::weight_normal(),
            false,
            TextAlign::Left,
            true,
            false,
        )?;
        let layout = self.text.create_layout(value, &fmt, w * s, h * s)?;
        let brush = solid_brush(self.ctx, self.display.hex(color, opacity))?;
        unsafe {
            self.ctx.DrawTextLayout(
                D2D_POINT_2F {
                    x: (self.x + x * s).round(),
                    y: (self.y + y * s).round(),
                },
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
        Ok(())
    }

    fn top_gradient_hairline(&self, height_px: f32) -> Result<()> {
        let s = self.scale;
        let rect = self.r([10.0, 0.0, WIDTH - 20.0, height_px]);
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: self.display.hex(CORAL, 0.95),
            },
            D2D1_GRADIENT_STOP {
                position: 0.52,
                color: self.display.hex(ROSE, 0.85),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: self.display.hex(VIOLET, 0.92),
            },
        ];
        let rt: ID2D1RenderTarget = self.ctx.cast()?;
        let coll = unsafe {
            rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        }?;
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
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: height_px * 0.5 * s,
            radiusY: height_px * 0.5 * s,
        };
        unsafe { self.ctx.FillRoundedRectangle(&rr, &brush) };
        Ok(())
    }

    fn draw_icon(&self, icon: RowIcon, cx: f32, cy: f32, color: u32, a: f32) -> Result<()> {
        match icon {
            RowIcon::Subtitles => {
                self.stroke([cx - 8., cy - 6., 16., 12.], 2., color, a, 1.5)?;
                self.line_segment(cx - 5., cy, cx + 5., cy, color, a, 1.5)?;
                self.line_segment(cx - 5., cy + 3., cx + 2., cy + 3., color, a, 1.5)?;
            }
            RowIcon::Radio => {
                self.stroke([cx - 8., cy - 4., 16., 11.], 2., color, a, 1.5)?;
                self.line_segment(cx - 5., cy - 4., cx + 4., cy - 8., color, a, 1.4)?;
                self.circle(cx - 3.5, cy + 1.5, 2.2, color, a, false, 1.3)?;
                self.line_segment(cx + 1.5, cy, cx + 5.5, cy, color, a, 1.3)?;
                self.line_segment(cx + 1.5, cy + 3., cx + 5.5, cy + 3., color, a, 1.3)?;
            }
            RowIcon::Lyrics => {
                self.circle(cx - 3.5, cy + 4., 2.4, color, a, true, 0.)?;
                self.circle(cx + 4.5, cy + 2., 2.4, color, a, true, 0.)?;
                self.line_segment(cx - 1.3, cy + 4., cx - 1.3, cy - 6., color, a, 1.6)?;
                self.line_segment(cx + 6.7, cy + 2., cx + 6.7, cy - 7.5, color, a, 1.6)?;
                self.line_segment(cx - 1.3, cy - 6., cx + 6.7, cy - 7.5, color, a, 1.8)?;
            }
            RowIcon::Pedestrian => {
                self.circle(cx, cy - 5.5, 2.6, color, a, true, 0.)?;
                self.line_segment(cx, cy - 2., cx, cy + 4.5, color, a, 1.8)?;
                self.line_segment(cx - 4., cy + 0.5, cx + 4., cy + 0.5, color, a, 1.6)?;
                self.line_segment(cx, cy + 4.5, cx - 3., cy + 8.5, color, a, 1.6)?;
                self.line_segment(cx, cy + 4.5, cx + 3., cy + 8.5, color, a, 1.6)?;
            }
            RowIcon::Style => {
                self.stroke([cx - 8., cy - 6., 16., 9.5], 4., color, a, 1.5)?;
                self.line_segment(cx - 2., cy + 3.5, cx, cy + 6.5, color, a, 1.5)?;
                self.line_segment(cx + 2., cy + 3.5, cx, cy + 6.5, color, a, 1.5)?;
            }
            RowIcon::Backdrop | RowIcon::Opacity => {
                self.fill([cx - 7., cy - 6., 14., 12.], 3., color, a * 0.35)?;
                self.stroke([cx - 7., cy - 6., 14., 12.], 3., color, a, 1.4)?;
            }
            RowIcon::Occlusion | RowIcon::Eye => {
                self.circle(cx, cy, 3.0, color, a, false, 1.5)?;
                self.line_segment(cx - 8., cy, cx - 3., cy - 4., color, a, 1.3)?;
                self.line_segment(cx + 3., cy - 4., cx + 8., cy, color, a, 1.3)?;
                self.line_segment(cx - 8., cy, cx - 3., cy + 4., color, a, 1.3)?;
                self.line_segment(cx + 3., cy + 4., cx + 8., cy, color, a, 1.3)?;
            }
            RowIcon::Police | RowIcon::Shield => {
                self.line_segment(cx, cy - 7.5, cx + 6.5, cy - 4.5, color, a, 1.5)?;
                self.line_segment(cx + 6.5, cy - 4.5, cx + 5.5, cy + 2., color, a, 1.5)?;
                self.line_segment(cx + 5.5, cy + 2., cx, cy + 7.5, color, a, 1.5)?;
                self.line_segment(cx, cy + 7.5, cx - 5.5, cy + 2., color, a, 1.5)?;
                self.line_segment(cx - 5.5, cy + 2., cx - 6.5, cy - 4.5, color, a, 1.5)?;
                self.line_segment(cx - 6.5, cy - 4.5, cx, cy - 7.5, color, a, 1.5)?;
            }
            RowIcon::Size | RowIcon::Outline => {
                self.line_segment(cx - 6., cy + 6., cx, cy - 6.5, color, a, 1.6)?;
                self.line_segment(cx + 6., cy + 6., cx, cy - 6.5, color, a, 1.6)?;
                self.line_segment(cx - 3.5, cy + 2., cx + 3.5, cy + 2., color, a, 1.5)?;
            }
            RowIcon::Sliders => {
                self.line_segment(cx - 7.5, cy - 4., cx + 7.5, cy - 4., color, a, 1.4)?;
                self.line_segment(cx - 7.5, cy + 3.5, cx + 7.5, cy + 3.5, color, a, 1.4)?;
                self.circle(cx - 2.5, cy - 4., 2.3, color, a, true, 0.)?;
                self.circle(cx + 3., cy + 3.5, 2.3, color, a, true, 0.)?;
            }
            RowIcon::Display => {
                self.stroke([cx - 8., cy - 6., 16., 10.5], 2., color, a, 1.5)?;
                self.line_segment(cx, cy + 4.5, cx, cy + 7.5, color, a, 1.5)?;
                self.line_segment(cx - 4., cy + 7.5, cx + 4., cy + 7.5, color, a, 1.5)?;
            }
            RowIcon::Clock => {
                self.circle(cx, cy, 7.0, color, a, false, 1.5)?;
                self.line_segment(cx, cy, cx, cy - 4., color, a, 1.5)?;
                self.line_segment(cx, cy, cx + 3.5, cy + 1.5, color, a, 1.5)?;
            }
            RowIcon::Location => {
                self.circle(cx, cy - 2., 4.2, color, a, false, 1.5)?;
                self.line_segment(cx - 3.2, cy + 1., cx, cy + 7., color, a, 1.5)?;
                self.line_segment(cx + 3.2, cy + 1., cx, cy + 7., color, a, 1.5)?;
            }
            RowIcon::Key => {
                self.circle(cx - 4., cy, 3.2, color, a, false, 1.5)?;
                self.line_segment(cx - 0.8, cy, cx + 7., cy, color, a, 1.5)?;
                self.line_segment(cx + 4.5, cy, cx + 4.5, cy + 3.2, color, a, 1.5)?;
            }
            RowIcon::Reset => {
                self.circle(cx, cy, 6.2, color, a, false, 1.5)?;
                self.line_segment(cx - 6.5, cy - 2., cx - 2.5, cy - 5., color, a, 1.5)?;
            }
            RowIcon::Log => {
                self.stroke([cx - 6., cy - 7., 12., 14.], 1.5, color, a, 1.4)?;
                self.line_segment(cx - 3., cy - 3., cx + 3., cy - 3., color, a, 1.3)?;
                self.line_segment(cx - 3., cy + 0.5, cx + 3., cy + 0.5, color, a, 1.3)?;
                self.line_segment(cx - 3., cy + 4., cx + 1., cy + 4., color, a, 1.3)?;
            }
        }
        Ok(())
    }

    fn draw_preview_card(&self, view: &PanelView, rx: f32, ry: f32, rh: f32) -> Result<()> {
        let s = self.scale;
        self.fill([rx, ry, RIGHT_COL_W, rh], 10., BG_CARD, 0.72)?;
        self.stroke([rx, ry, RIGHT_COL_W, rh], 10., RULE, 0.10, 1.0)?;

        let img_pad = 14.0;
        let img_w = RIGHT_COL_W - img_pad * 2.0;
        let img_h = (rh * 0.56).clamp(150.0, 210.0);
        let ix = rx + img_pad;
        let iy = ry + img_pad;

        let clip_rect = self.r([ix, iy, img_w, img_h]);
        unsafe {
            self.ctx
                .PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }

        if let Some(bmp) = create_preview_bitmap(self.ctx) {
            let bmp_sz = unsafe { bmp.GetSize() };
            let src_ar = bmp_sz.width / bmp_sz.height.max(1.0);
            let dst_ar = img_w / img_h.max(1.0);
            let (sx, sy, sw, sh) = if src_ar > dst_ar {
                let sw = bmp_sz.height * dst_ar;
                ((bmp_sz.width - sw) * 0.42, 0.0, sw, bmp_sz.height)
            } else {
                let sh = bmp_sz.width / dst_ar;
                (0.0, (bmp_sz.height - sh) * 0.5, bmp_sz.width, sh)
            };
            let src_rect = D2D_RECT_F {
                left: sx,
                top: sy,
                right: sx + sw,
                bottom: sy + sh,
            };
            unsafe {
                self.ctx.DrawBitmap(
                    &bmp,
                    Some(&clip_rect),
                    1.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    Some(&src_rect),
                    None,
                );
            }
        } else {
            self.fill([ix, iy, img_w, img_h], 0., 0x1D1A24, 1.0)?;
        }

        // Draw live preview of the user's chosen caption style above the woman in purple!
        let (style, bg_pct, outline_on) = view.preview_style;
        let bg_opacity = (bg_pct as f32 / 100.0).clamp(0.0, 1.0);
        let prev_outline = self.text.outline;
        let _ = (prev_outline, outline_on);
        let font_px = 14.5 * s;
        let max_w = (img_w * 0.78) * s;
        if let Ok(layout) = OverheadLayout::new(
            self.text,
            ("It was hot. The sun was out.", None),
            font_px,
            max_w,
            img_h * s,
            s,
            1.0,
        ) {
            let mut prev_transform = Matrix3x2::identity();
            unsafe { self.ctx.GetTransform(&mut prev_transform) };
            // Woman sits roughly near center-bottom of the cleaned preview image.
            let anchor_x = self.x + (ix + img_w * 0.48) * s;
            let anchor_y = self.y + (iy + img_h * 0.68) * s;
            let box_cx = self.x + (ix + img_w * 0.44) * s;
            let box_y = anchor_y - layout.height - font_px * 1.45;
            let draw_x = box_cx - max_w * 0.5;
            let anchor_dx = anchor_x - box_cx;
            let anchor_dy = 0.0;
            let _ = draw_overhead_styled(
                self.ctx,
                self.text,
                self.display,
                &layout,
                draw_x,
                box_y,
                max_w,
                style,
                bg_opacity,
                anchor_dx,
                anchor_dy,
                1.0,
                true,
                0,
            );
            unsafe { self.ctx.SetTransform(&prev_transform) };
        }

        unsafe { self.ctx.PopAxisAlignedClip() };
        self.stroke([ix, iy, img_w, img_h], 6., RULE, 0.14, 1.0)?;

        // Selected setting title + terse plain-English description below the preview.
        let desc_y = iy + img_h + 22.0;
        if let Some(sel) = view.rows.get(view.selected) {
            self.text_single(
                sel.label,
                [rx + 18., desc_y, RIGHT_COL_W - 36.],
                20.,
                TextAlign::Left,
                WHITE,
                1.0,
                true,
            )?;
            self.text_wrapped(
                view.description,
                [rx + 18., desc_y + 22., RIGHT_COL_W - 36., rh - img_h - 62.],
                15.,
                TEXT_DIM,
                0.86,
            )?;
        }
        Ok(())
    }

    fn paint(&self, view: &PanelView, height: f32) -> Result<()> {
        use TextAlign::*;
        // Soft drop shadow behind frosted glass container.
        self.fill([-6., 8., WIDTH + 12., height + 10.], 18., 0x000000, 0.34)?;
        self.fill([0., 0., WIDTH, height], 14., BG_PANEL, 0.94)?;
        self.stroke([0., 0., WIDTH, height], 14., RULE, 0.12, 1.0)?;
        self.top_gradient_hairline(2.5)?;

        // Header: crisp bold title + Saved / warning pill.
        self.text_single(
            "LEONIDASUB",
            [PAD_X, 42., 340.],
            28.,
            Left,
            WHITE,
            1.0,
            true,
        )?;

        let (pill_text, pill_color) = if let Some((notice, is_warn)) = view.notice {
            (notice, if is_warn { WARNING } else { SUCCESS })
        } else {
            ("Saved", SUCCESS)
        };
        let pill_w = (pill_text.chars().count() as f32 * 9.0 + 38.0).clamp(84.0, 260.0);
        let pill_x = WIDTH - PAD_X - pill_w;
        self.fill([pill_x, 26., pill_w, 30.], 15., pill_color, 0.14)?;
        self.stroke([pill_x, 26., pill_w, 30.], 15., pill_color, 0.38, 1.0)?;
        self.circle(pill_x + 15., 41., 4.0, pill_color, 0.98, true, 0.)?;
        self.text_single(
            pill_text,
            [pill_x + 25., 41., pill_w - 34.],
            14.,
            Left,
            pill_color,
            1.0,
            true,
        )?;

        // Tabs bar with warm-coral active indicator.
        let tab_y = 92.0;
        let full_w = WIDTH - PAD_X * 2.0;
        self.fill([PAD_X, HEADER_H - 1.5, full_w, 1.0], 0., RULE, 0.12)?;
        let tab_w = 132.0;
        for (i, label) in view.tabs.iter().enumerate() {
            let tx = PAD_X + tab_w * i as f32;
            let active = i == view.page;
            self.text_single(
                &label.to_ascii_uppercase(),
                [tx, tab_y, tab_w - 10.],
                14.5,
                Left,
                if active { WHITE } else { MUTED },
                if active { 1.0 } else { 0.85 },
                active,
            )?;
            if active {
                let bar_w = (label.len() as f32 * 9.2 + 6.0).min(tab_w - 16.0);
                self.fill([tx, HEADER_H - 3.0, bar_w, 2.8], 1.4, CORAL, 1.0)?;
            }
        }

        // Left column: settings rows.
        let body_y = HEADER_H + 18.0;
        let rows_count = view.rows.len().max(1);
        let right_h = (rows_count as f32 * ROW_H).max(320.0);

        for (i, row) in view.rows.iter().enumerate() {
            let ry = body_y + ROW_H * i as f32;
            let cy = ry + ROW_H * 0.5;
            let selected = i == view.selected;
            let dim = if row.enabled { 1.0 } else { 0.42 };

            if selected {
                self.fill(
                    [PAD_X - 10., ry + 3., LEFT_COL_W + 20., ROW_H - 6.],
                    8.,
                    RULE,
                    0.08,
                )?;
                self.stroke(
                    [PAD_X - 10., ry + 3., LEFT_COL_W + 20., ROW_H - 6.],
                    8.,
                    RULE,
                    0.14,
                    1.0,
                )?;
                self.fill([PAD_X - 10., ry + 13., 3.5, ROW_H - 26.], 1.8, CORAL, 1.0)?;
            } else if i + 1 < view.rows.len() {
                self.fill([PAD_X, ry + ROW_H - 0.5, LEFT_COL_W, 0.8], 0., RULE, 0.06)?;
            }

            let fg = if selected { WHITE } else { TEXT_DIM };
            self.draw_icon(
                row.icon,
                PAD_X + 12.,
                cy,
                if selected { CORAL } else { fg },
                dim,
            )?;
            self.text_single(
                row.label,
                [PAD_X + 34., cy, 240.],
                17.,
                Left,
                fg,
                dim,
                selected,
            )?;

            let right_edge = PAD_X + LEFT_COL_W - 6.0;
            if let Some(on) = row.switch {
                self.text_single(
                    &row.value,
                    [right_edge - 122., cy, 62.],
                    15.,
                    Right,
                    if on { CORAL } else { MUTED },
                    dim,
                    on,
                )?;
                let sx = right_edge - 46.;
                self.fill(
                    [sx, cy - 11., 44., 22.],
                    11.,
                    if on { CORAL } else { 0x353844 },
                    dim,
                )?;
                self.fill(
                    [if on { sx + 25. } else { sx + 3. }, cy - 8., 16., 16.],
                    8.,
                    WHITE,
                    dim,
                )?;
            } else if let Some(pct) = row.slider {
                let track_w = 138.0;
                let tx = right_edge - track_w - 58.0;
                self.fill([tx, cy - 2.5, track_w, 5.], 2.5, 0x343744, dim)?;
                let fill_w = (track_w * (pct as f32 / 100.0)).max(0.0);
                if fill_w > 0.5 {
                    self.fill([tx, cy - 2.5, fill_w, 5.], 2.5, CORAL, dim)?;
                }
                self.circle(tx + fill_w, cy, 6.5, WHITE, dim, true, 0.)?;
                self.text_single(
                    &row.value,
                    [right_edge - 52., cy, 52.],
                    15.,
                    Right,
                    WHITE,
                    dim,
                    true,
                )?;
            } else if row.is_selector {
                self.text_single(
                    "‹",
                    [right_edge - 210., cy, 20.],
                    20.,
                    Center,
                    if selected { CORAL } else { MUTED },
                    dim,
                    true,
                )?;
                self.text_single(
                    &row.value,
                    [right_edge - 190., cy, 170.],
                    15.5,
                    Center,
                    if selected { WHITE } else { TEXT_DIM },
                    dim,
                    selected,
                )?;
                self.text_single(
                    "›",
                    [right_edge - 20., cy, 20.],
                    20.,
                    Center,
                    if selected { CORAL } else { MUTED },
                    dim,
                    true,
                )?;
            } else {
                self.text_single(
                    &row.value,
                    [right_edge - 220., cy, 220.],
                    15.5,
                    Right,
                    if selected { CORAL } else { WHITE },
                    dim,
                    true,
                )?;
            }
        }

        // Right column: live preview card + description.
        let right_x = PAD_X + LEFT_COL_W + COL_GAP;
        self.draw_preview_card(view, right_x, body_y + 3., right_h - 6.)?;

        // Slim footer keycap hints (auto-switches between Keyboard & PlayStation glyphs).
        let foot_y = height - FOOTER_H;
        self.fill([PAD_X, foot_y, full_w, 0.9], 0., RULE, 0.10)?;
        let hy = foot_y + FOOTER_H * 0.5;
        let mut cursor_x = PAD_X;
        for &(key, label) in &view.hints {
            let kw = (key.chars().count() as f32 * 8.2 + 20.0).max(34.0);
            self.fill([cursor_x, hy - 13., kw, 26.], 5., BG_KEYCAP, 0.95)?;
            self.stroke([cursor_x, hy - 13., kw, 26.], 5., RULE, 0.14, 1.0)?;
            self.text_single(key, [cursor_x, hy, kw], 13., Center, WHITE, 0.95, true)?;
            let lw = (label.chars().count() as f32 * 8.2 + 12.0).max(40.0);
            self.text_single(
                label,
                [cursor_x + kw + 8., hy, lw],
                13.5,
                Left,
                MUTED,
                0.92,
                false,
            )?;
            cursor_x += kw + lw + 22.0;
            if cursor_x > WIDTH - PAD_X - 40.0 {
                break;
            }
        }
        Ok(())
    }
}

pub(crate) fn draw(
    ctx: &ID2D1DeviceContext,
    text: &TextEngine,
    display: &DisplayColorInfo,
    view: &PanelView,
    w: f32,
    h: f32,
) -> Result<()> {
    let rows_h = (view.rows.len().max(1) as f32 * ROW_H).max(320.0);
    let height = HEADER_H + 18.0 + rows_h + 20.0 + FOOTER_H;
    let scale = (h / 1080.0)
        .max(0.72)
        .min(w / (WIDTH + 48.0))
        .min(h / (height + 48.0));
    let canvas = Canvas {
        ctx,
        text,
        display,
        scale,
        x: ((w - WIDTH * scale) * 0.5).round(),
        y: ((h - height * scale) * 0.5).round(),
    };
    canvas.paint(view, height)
}
