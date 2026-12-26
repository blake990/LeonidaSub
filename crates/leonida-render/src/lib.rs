//! DirectComposition + Direct2D/DirectWrite subtitle renderer (CPU WARP default).

pub mod dcomp;
pub mod hdr;
pub mod history;
pub mod host;
pub mod layered;
pub mod lyrics;
pub mod overhead;
pub mod police;
pub mod radio;
mod settings;
pub mod text;
mod util;

pub use hdr::{compute_white_scale, resolve_paper_white_nits, srgb_to_linear, DisplayColorInfo};
pub use host::{OverlayHost, OverlayHostOptions, OverlayInitReport, PresentedPolice};
pub use overhead::{
    compute_overhead_font_px, solve_overhead_layout, solve_overhead_layout_ex, OverheadAnimator,
    OverheadBoxInput, OverheadGap, PlacedOverheadBox, ScreenRect,
};
pub use util::emergency_hide_overlay_hwnd;
