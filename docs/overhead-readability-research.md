# Overhead Subtitle Readability, Smoothing & Direct2D/DirectComposition Research

Primary-source findings for a Windows x64 Rust overlay (DirectComposition + Direct2D 1.1 + DirectWrite) sampling NPC head positions on a game script thread and updating DComp visuals on a separate overlay thread.

---

## 1. Overhead / World-Space Caption Smoothing & Jitter Reduction

### 1.1 One Euro Filter (Casiez, Roussel, Vogel — CHI 2012)

A first-order adaptive low-pass filter whose cutoff frequency scales linearly with signal speed: heavy smoothing at low speeds (eliminating micro-jitter at rest) and high cutoff at high speeds (minimizing lag during camera pans/whips).

**Exact equations (discrete time, variable step $T_e = t_i - t_{i-1}$):**

1. Time constant and smoothing factor for any cutoff frequency $f_c > 0$ (Hz):
   $$\tau = \frac{1}{2\pi f_c}, \qquad \alpha(T_e, f_c) = \frac{1}{1 + \tau / T_e}$$
   *(Equivalently $\alpha = \frac{2\pi f_c T_e}{1 + 2\pi f_c T_e}$, bounded in $(0, 1)$ for all $T_e > 0, f_c > 0$ — unconditionally stable across variable frame rates.)*

2. Raw signal derivative (speed estimate; $0$ on first sample):
   $$\dot{x}_i = \frac{x_i - \hat{x}_{i-1}}{T_e}$$

3. Filtered derivative using fixed cutoff $f_{c,d}$ (`dcutoff`):
   $$\hat{\dot{x}}_i = \alpha_d \dot{x}_i + (1 - \alpha_d)\hat{\dot{x}}_{i-1}, \qquad \alpha_d = \alpha(T_e, f_{c,d})$$

4. Adaptive signal cutoff frequency:
   $$f_{c,i} = f_{c,\min} + \beta \cdot |\hat{\dot{x}}_i|$$

5. Filtered output:
   $$\hat{x}_i = \alpha_i x_i + (1 - \alpha_i)\hat{x}_{i-1}, \qquad \alpha_i = \alpha(T_e, f_{c,i})$$

**2D screen-space application note:** Filter X and Y with a **shared scalar speed** $v = \sqrt{\hat{\dot{x}}^2 + \hat{\dot{y}}^2}$ (or Euclidean step magnitude) rather than completely independent per-axis cutoffs; independent axes cause slight diagonal corner-lag during diagonal camera pans because the slower axis stays heavily damped while the faster axis snaps ahead.

**Official tuning procedure (Casiez et al.):**
1. Fix `dcutoff` $= 1.0\text{ Hz}$ (rarely needs tuning; prevents raw derivative noise from causing cutoff spikes).
2. Set `beta` $= 0$ and start `mincutoff` $= 1.0\text{ Hz}$.
3. Observe a **stationary/slowly moving** NPC head: decrease `mincutoff` until resting micro-jitter disappears without sluggish drift. (Typical screen-space pixel starting range: `0.5`–`1.5 Hz`; lower kills more bone/projection jitter.)
4. Pan the camera **quickly** back and forth: increase `beta` by orders of magnitude until pan lag becomes imperceptible. Because `beta` multiplies units/sec, it is **unit-dependent** (screen pixels/sec vs normalized `[0..1]`/sec differ by ~1000×). Start around `0.001`–`0.007` when filtering pixel coordinates (or normalize by viewport height so tuning stays resolution-independent across 1080p/1440p/4K).
5. Reset filter state on teleport, occlusion re-appearance, camera cut, or `dt > 0.25 s` to avoid dragging a caption across the screen.

**Primary sources:**
- Casiez, G., Roussel, N., & Vogel, D. (2012). *1€ Filter: A Simple Speed-based Low-pass Filter for Noisy Input in Interactive Systems.* CHI '12, pp. 2527–2530. https://doi.org/10.1145/2207676.2208639
- Official project page, reference code & tuning guide: https://casiez.net/1euro/

---

### 1.2 Complementary Techniques

| Technique | Math / Mechanism | Best Use | Pitfall |
|---|---|---|---|
| **Deadzone + Hysteresis** | Freeze target while $\|x - x_{\text{anchor}}\| < r_{\text{enter}}$; unlock only when $> r_{\text{exit}}$ ($r_{\text{exit}} > r_{\text{enter}}$, e.g. `1.5 px` enter / `3.0 px` exit) | Eliminates sub-pixel bone idle breathing when camera is locked | Alone, causes visible "breakaway pop" when crossing $r_{\text{exit}}$; only use with a very small threshold *upstream* of smoothing or snap the exit delta smoothly |
| **Critically Damped Spring (`SmoothDamp`)** | *Game Programming Gems 4*, Ch. 1.10 (Thomas Lowe): $\omega = 2 / t_{\text{sm}}$, $u = \omega \Delta t$, $e^{-\omega\Delta t} \approx \frac{1}{1 + u + 0.48u^2 + 0.235u^3}$ | Unconditionally overshoot-free catch-up between discrete script-thread samples | Fixed $t_{\text{sm}}$ trades rest stability against pan lag; less adaptive than 1€ unless $t_{\text{sm}}$ varies with speed. Combine with `maxSpeed` clamp only for soft transitions — hard velocity clamping causes trailing during rapid mouse flicks |
| **Camera-cut / jump bypass** | If $\|x_i - \hat{x}_{i-1}\| > \tau_{\text{snap}}$ (e.g. >15% viewport width in one tick), snap $\hat{x}_i \leftarrow x_i$ and zero velocity | Prevents streak/fly-in after cutscenes, fast turns, or NPC respawn | Must distinguish real camera whip from single-frame bone projection glitch |

**Reference:** Lowe, T. (2004). *Critically Damped Ease-In/Ease-Out Smoothing.* *Game Programming Gems 4*, Ch. 1.10 (basis of `SmoothDamp`).

---

### 1.3 Script-Thread vs Overlay-Thread Coupling & DirectComposition Best Practices

**Why script-thread sampling + DComp visual updates wobble:**
1. **Beat / aliasing jitter:** If the game script thread emits new `(x, y)` samples at a different/variable cadence than the overlay/DWM compositor refresh (e.g., 55–80 Hz game ticks vs 120–240 Hz display), pushing raw stepped coordinates into `SetOffsetX`/`SetOffsetY` creates uneven frame-to-frame deltas (0 px, 0 px, 6 px, 0 px…).
2. **Restarting `IDCompositionAnimation` every tick causes discontinuity/wobble:** Per Microsoft Learn, calling `IDCompositionVisual::SetOffsetX(IDCompositionAnimation*)` makes an internal copy and **replaces** any prior animation. With `IDCompositionAnimation::AddCubic(beginOffset, d, c, b, a)` evaluating $x(t)=at^3+bt^2+ct+d$:
   - If the new animation starts at a different position or resets the linear/velocity term (`c = 0`) on every sample update, every tick introduces a $C^0$/$C^1$ kink (perceived micro-stutter/rubber-banding).
   - Over-extrapolating velocity (`c`) when a camera suddenly stops causes visible **overshoot**.
3. **Recommended architecture for dual-thread overlay:**
   - **Stamp every script-thread sample with QPC timestamp (`QueryPerformanceCounter`).** Keep a lock-free latest sample (or 2-sample ring buffer) with `(x, y, vx, vy, qpc_time)` and a generation/cut flag.
   - **Pace the overlay thread to the compositor:**
     - **Windows 11 (Build 22000+):** Use `DCompositionWaitForCompositorClock(count, handles, timeoutInMs)` instead of `Sleep` or tight spin loops. It synchronizes directly to the system compositor clock across multi-monitor/mixed-refresh setups.
     - **Fallback (Windows 10):** Use `IDCompositionDevice::GetFrameStatistics(&stats)` (`lastFrameTime`, `currentCompositionRate`, `currentTime`, `timeFrequency`, `nextEstimatedFrameTime`) to evaluate the smoothed position precisely at `nextEstimatedFrameTime`.
   - **Prefer static `IDCompositionVisual::SetOffsetX(float)` / `SetOffsetY(float)` updated once per compositor tick** driven by your own QPC-timed One Euro Filter / critically damped spring, rather than recreating `IDCompositionAnimation` every game tick. Per Microsoft Learn, `SetOffsetX`/`SetOffsetY` are lighter and faster than separate `IDCompositionTranslateTransform` objects when only 2D translation is needed.
   - **Batch and `Commit()` once per frame:** Update all active subtitle visuals, then issue a single `IDCompositionDevice2::Commit()`.
   - **Sub-pixel positioning on DComp visuals:** DirectComposition accepts floating-point offsets and performs subpixel-aware compositing/grayscale coverage automatically when a surface is not strictly integer-aligned. Keep `SetOffsetX`/`SetOffsetY` as unrounded floats during motion; avoid `round()`ing offsets on a moving caption (causes 1-pixel staircase wobble). For unscaled 1:1 surfaces with smooth sub-pixel motion, verify `IDCompositionVisual::SetBitmapInterpolationMode` (linear avoids nearest-neighbor pixel-hopping shimmer on fractional coordinates).

**Primary sources:**
- `DCompositionWaitForCompositorClock`: https://learn.microsoft.com/windows/win32/api/dcomp/nf-dcomp-dcompositionwaitforcompositorclock
- `IDCompositionVisual::SetOffsetX` (animation replacement & copying behavior): Microsoft Learn Win32 DirectComposition API (`dcomp.h`)
- `IDCompositionAnimation::AddCubic`: Microsoft Learn Win32 DirectComposition API (`dcomp.h`)
- `DCOMPOSITION_FRAME_STATISTICS` / `IDCompositionDevice::GetFrameStatistics`: Microsoft Learn Win32 DirectComposition API (`dcomp.h`)
- `IDCompositionDevice2::Commit` & error codes: https://learn.microsoft.com/en-us/windows/win32/directcomp/directcomposition-error-codes

---

## 2. Readability & Contrast Without Overwhelming the Scene

### 2.1 Xbox Accessibility Guidelines (XAG 104: Subtitles and Captions)

- **Default font size:** Must meet or exceed **XAG 101** minimums (26 px at 1080p / 52 px at 4K on console viewing distances; desktop monitors viewed closer can scale down proportionately, but subtitles should use **larger defaults** than UI labels because dialogue flashes briefly). Support player scaling up to **200%** of minimum default size.
- **Background container & opacity:** Require either a solid/semi-opaque background behind subtitles or a user option to enable one. **Background opacity must be adjustable from 0% to 100%** so players who need maximum contrast can use an opaque box while players who find boxes intrusive can dial opacity down (e.g., relying on outline/shadow or subtle scrim).
- **Line count & length:** Display **no more than 2 lines** at once (3 lines only in exceptional cases). Keep lines under **~40 characters** where possible for rapid parsing.
- **Line breaks:** Prefer natural linguistic/manual line breaks (punctuation, clause boundaries) over arbitrary automatic wrapping.
- **Speaker ID / spatial cues:** Clearly identify speakers when new speakers talk; world-space overhead placement natively satisfies directional/spatial attribution when visible on-screen.

**Primary source:** Xbox Accessibility Guideline 104: Subtitles and captions (`learn.microsoft.com` / `docs.xbox.com` Xbox Accessibility Guidelines).

---

### 2.2 BBC Subtitle Guidelines

- **Reading speed:** Target **160–180 words per minute (WPM)** (~0.33–0.375 s/word; minimum display duration tied to ~0.3 s/word).
- **Line limits & width:** Max **2 lines** for 16:9 landscape; historically ~37 characters/line (Teletext), modern 16:9 online target ~68% of frame width.
- **Line breaking:** Break cleanly at punctuation (periods, commas, dashes) or clause boundaries; do not split tightly bound grammatical units (e.g. article + noun, preposition + phrase).
- **Contrast over variable video:** White/yellow text alone fails over bright footage. Use a strong dark **outline (stroke)**, **background box**, or **shadow**; notes that standalone soft drop shadows can leave glyph edges exposed over chaotic/high-frequency footage compared to crisp full outlines or translucent background boxes.
- **Safe areas:** Keep text inside title-safe bounds and away from faces, UI overlays, and key action. (For overhead GTA captions: clamp inside viewport title-safe margins and keep a small vertical clearance above the head anchor.)

**Primary sources:**
- BBC Subtitle Guidelines repository: https://github.com/bbc/subtitle-guidelines
- BBC TTML Validator (enforces BBC Subtitle Guidelines constraints): https://github.com/bbc/ttml-validator

---

### 2.3 W3C WCAG 2.2 Contrast Formulas & Math Comparison

**Relative luminance (sRGB, IEC threshold `0.04045` updated May 2021):**
$$L = 0.2126 R + 0.7152 G + 0.0722 B$$
where for each channel $c_{sRGB} = c_{8\text{bit}} / 255$:
$$c = \begin{cases} c_{sRGB} / 12.92 & c_{sRGB} \le 0.04045 \\ \left(\frac{c_{sRGB} + 0.055}{1.055}\right)^{2.4} & c_{sRGB} > 0.04045 \end{cases}$$

**Contrast ratio:**
$$\text{CR} = \frac{L_1 + 0.05}{L_2 + 0.05} \qquad (L_1 \ge L_2)$$

**Thresholds:**
- **SC 1.4.3 Contrast (Minimum, AA):** **4.5:1** normal text; **3.0:1** large text (≥18 pt or ≥14 pt bold).
- **SC 1.4.6 Contrast (Enhanced, AAA):** **7.0:1** normal text; **4.5:1** large text.

**Computed contrast against variable GTA-like scenes** *(computed from WCAG 2.2 formula; `sun = #FFFFFF` L=1.000, `sky = (230,240,255)` L=0.864, `concrete = (140,140,145)` L=0.264, `asphalt = (35,38,42)` L=0.019, `outline = #141418` L=0.007, `near-white = #F2F2F5` L=0.890)*:

| Technique | vs Sun (`#FFFFFF`) | vs Sky (`230,240,255`) | vs Concrete (`140,140,145`) | vs Asphalt (`35,38,42`) | Visual Intrusion |
|---|---|---|---|---|---|
| **Bare white text** (no edge/box) | **1.00:1** (invisible) | **1.15:1** (invisible) | 3.35:1 (AA large only) | 15.19:1 | None |
| **Opaque dark outline `#141418` around `#FFFFFF`** | Fill↔outline: **18.37:1**; outline↔sun: **18.37:1** | Fill↔outline: **18.37:1**; outline↔sky: **15.99:1** | Fill↔outline: **18.37:1** | Fill↔asphalt: **15.19:1** | Very low (tracks glyph silhouette only) |
| **Opaque dark outline `#141418` around `#F2F2F5`** | Fill↔outline: **16.44:1**; outline↔sun: **18.37:1** | Fill↔outline: **16.44:1** | Fill↔outline: **16.44:1** | Fill↔asphalt: **13.59:1** | Very low (softer glare than `#FFFFFF`) |
| **Dark scrim `#0C0C10` @ α=0.25** (sRGB / **linear** blend) | 1.78:1 / **1.31:1** | 2.02:1 / **1.50:1** | — | — | Very low (fails AA on bright sky!) |
| **Dark scrim `#0C0C10` @ α=0.45** (sRGB / **linear** blend) | 3.12:1 / **1.75:1** | 3.50:1 / **1.99:1** | — | — | Moderate |
| **Dark scrim `#0C0C10` @ α=0.55** (sRGB / **linear** blend) | 4.32:1 / **2.09:1** | 4.79:1 / **2.38:1** | — | — | Medium-high |
| **Dark scrim `#0C0C10` @ α=0.75** (sRGB / **linear** blend) | 9.01:1 / **3.47:1** | 9.59:1 / **3.91:1** | — | — | High (feels like a heavy black UI box) |

**Minimum pure-black scrim alpha needed over pure white (`L=1.0`):**

| Target CR | White `#FFFFFF` (sRGB blend / **linear blend**) | Near-white `#F2F2F5` (sRGB blend / **linear blend**) |
|---|---|---|
| **3.0:1** (AA Large) | α = 0.42 / **0.70** | α = 0.45 / **0.74** |
| **4.5:1** (AA Normal) | α = 0.54 / **0.82** | α = 0.57 / **0.84** |
| **7.0:1** (AAA Normal) | α = 0.65 / **0.90** | α = 0.68 / **0.92** |

**Key mathematical takeaway:**
- A **low-alpha pill scrim alone (α = 0.25–0.40) mathematically fails WCAG AA (4.5:1)** against bright sky/sunlight — especially under linear-light compositing (HDR/scRGB), where you would need α ≥ 0.82 just to hit 4.5:1!
- A **full opaque/near-opaque contour outline** guarantees **16–18:1 internal fill-to-edge contrast regardless of background luminance**, keeping the visual footprint minimal (no blocky box obscuring vehicles/NPCs).
- **Soft Gaussian halo / blurred shadow** only hits ~4.5:1 on bright sky if its *peak opacity behind the glyph* reaches **α ≥ 0.54 (sRGB) / α ≥ 0.82 (linear)** — a faint diffuse shadow alone washes out against noon skies, **whereas combining a crisp thin outline + subtle wide soft shadow (or optional 0–100% user-adjustable pill scrim per XAG 104)** achieves AAA-grade legibility across sun, foliage, neon, and dark asphalt without heavy boxes.

**Primary source:** W3C WCAG 2.2 Specification (`w3.org/TR/WCAG22/` — relative luminance, SC 1.4.3 Contrast (Minimum), SC 1.4.6 Contrast (Enhanced)).

---

## 3. Direct2D / DirectWrite Rendering Techniques for Crisp Floating Text

### 3.1 Comparison vs Current 8-Direction Hard Offset (`DrawTextLayout` at `#141418`)

| Method | Visual Quality & Corner Continuity | Performance / Surface Cost | Key Tradeoffs & Gotchas |
|---|---|---|---|
| **Current: 8-direction offset `DrawTextLayout`** | Stair-stepped/notched silhouettes on diagonal strokes & thick radii (>1.5 px); thin/uneven diagonal thickness because 8 discrete samples miss intermediate angles | Lowest shader complexity (9 draw calls to cached surface) | Fine at `1.0 px` offset, looks crunchy/dirty at `1.5–2.5 px` or DPI scaling; still acceptable if cached per-line rather than redrawn every frame |
| **`IDWriteTextRenderer` + `GetGlyphRunOutline` → `DrawGeometry` (stroke) + `FillGeometry`** | **Crispest true uniform contour** at any stroke width & DPI; smooth round joins (`D2D1_LINE_JOIN_ROUND`) eliminate miter spikes and diagonal gaps | One-time geometry build + rasterize per text change; **very fast when cached in `IDCompositionSurface`** | **Stroke first (2× desired outer width, since Direct2D centers strokes on the path), then fill on top** (or draw fill with `DrawTextLayout` so interior glyph hinting matches normal text; note `GetGlyphRunOutline` returns unhinted vector outlines — verify stroke+fill alignment under `NO_SNAP`). Slightly loses font-internal ClearType/subpixel hinting, which doesn't matter anyway for grayscale moving text. |
| **`CLSID_D2D1Shadow` / `CLSID_D2D1GaussianBlur` halo behind text** | Smooth, cinematic, non-blocky halo that softens high-frequency background noise (foliage, brick, chain-link fences) better than a hard rim alone | GPU effect pass when rasterizing/caching the text surface; practically free if cached per line (not re-run per motion frame) | **Must pad surface bounds** (see 3.3). A single low-alpha blur looks muddy and fails on bright sky; layer a tight dark stroke (or high-alpha tight blur, e.g., `std_dev = 1.0–1.5`, α ≈ 0.85) under a wider subtle ambient halo (`std_dev = 3.0–5.0`, α ≈ 0.45) or pair `GetGlyphRunOutline` stroke + `CLSID_D2D1Shadow`. |

**Critical Direct2D `CLSID_D2D1Shadow` & `CLSID_D2D1GaussianBlur` API details:**
- `D2D1_SHADOW_PROP_BLUR_STANDARD_DEVIATION` (default `3.0f` DIPs): effective kernel blur radius $\approx 3 \times \sigma$ DIPs.
- `D2D1_SHADOW_PROP_COLOR` (`D2D1_VECTOR_4F` RGBA): **MUST be straight alpha**, NOT premultiplied — Direct2D multiplies it with the source image alpha internally.
- `D2D1_GAUSSIANBLUR_PROP_BORDER_MODE`: default `D2D1_BORDER_MODE_SOFT` expands output bounds by the blur kernel so edges fade cleanly instead of clipping abruptly against the bitmap border.
- `D2D1_SHADOW_PROP_OPTIMIZATION` / `D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION`: use `BALANCED` (default) or `QUALITY` when caching into an offscreen surface once per subtitle line.

**Best hybrid rendering stack (recommended):**
1. Draw **stroke outline** behind text via `IDWriteTextRenderer` + `IDWriteFontFace::GetGlyphRunOutline` with `D2D1_LINE_JOIN_ROUND` (e.g., `stroke_width = 2.0–2.8 DIPs` → `1.0–1.4 DIPs` visible outer rim in `#101014` or `#141418`).
2. Layer a subtle soft **`CLSID_D2D1Shadow`** (`std_dev ≈ 3.0–4.0 DIPs`, straight alpha `(0, 0, 0, 0.50)`) behind the stroked glyphs to break up high-frequency foliage/UI noise.
3. Draw the **fill** on top in slightly warm/softened near-white (`#F2F2F5`–`#F8F8FA`) — preserves **>16:1** fill-to-outline contrast while avoiding harsh clipping glare against dark night streets.
4. Keep an optional **low-alpha rounded pill scrim** behind it (user slider `0%`–`100%` to satisfy XAG 104, default `0%` or subtle `25–35%` when player wants extra comfort).
5. **Cache the composed text+outline+shadow into the `IDCompositionSurface` once per subtitle change/resize/DPI change**; on movement frames, only update visual `SetOffsetX`/`SetOffsetY` + `Commit()`.

**Primary sources:**
- `IDWriteFontFace::GetGlyphRunOutline`: https://learn.microsoft.com/windows/win32/api/dwrite/nf-dwrite-idwritefontface-getglyphrunoutline
- `IDWriteTextRenderer`: https://learn.microsoft.com/windows/win32/api/dwrite/nn-dwrite-idwritetextrenderer
- *Render Using a Custom Text Renderer*: https://learn.microsoft.com/windows/win32/directwrite/how-to-implement-a-custom-text-renderer
- *DirectWrite Hello World `CustomTextRenderer.cpp`*: https://github.com/Microsoft/Windows-classic-samples/blob/main/Samples/Win7Samples/multimedia/DirectWrite/HelloWorld/CustomTextRenderer.cpp
- Direct2D Shadow effect (`CLSID_D2D1Shadow`): https://learn.microsoft.com/windows/win32/direct2d/shadow-effect
- Direct2D Gaussian Blur effect (`CLSID_D2D1GaussianBlur`): https://learn.microsoft.com/windows/win32/direct2d/gaussian-blur

---

### 3.2 Sub-Pixel vs Pixel-Aligned Text Snapping & Antialiasing

- **`D2D1_DRAW_TEXT_OPTIONS_NO_SNAP` (`0x00000001`):** Disables vertical snapping of text baselines to integer pixel boundaries. Microsoft Learn explicitly recommends this option **"for text that is being animated"** — snapping causes visible vertical stair-stepping/shimmering during slow vertical camera tilt or bobbing.
- **`D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE`:** Disables RGB sub-pixel ClearType rendering. Mandatory for transparent DirectComposition surfaces (surfaces with alpha channels fall back or produce RGB color fringing otherwise) and for any moving/composited text. Also faster than ClearType.
- **Avoid `D2D1_DRAW_TEXT_OPTIONS_CLIP`** when drawing stroked/outlined or shadowed text into a tight layout rect, or descenders/overhangs/strokes will be clipped.
- **Performance rule:** Prefer `ID2D1DeviceContext::DrawTextLayout` (pre-built `IDWriteTextLayout`) over `DrawText` whenever text is drawn more than once.

**Primary sources:**
- `D2D1_TEXT_ANTIALIAS_MODE`: https://learn.microsoft.com/windows/win32/api/d2d1/ne-d2d1-d2d1_text_antialias_mode
- `ID2D1DeviceContext4::DrawTextLayout`: https://learn.microsoft.com/windows/win32/api/d2d1_3/nf-d2d1_3-id2d1devicecontext4-drawtextlayout
- *Improving the performance of Direct2D apps*: https://learn.microsoft.com/windows/win32/direct2d/improving-direct2d-performance

---

### 3.3 Offscreen Surface Padding, Premultiplied Alpha & HDR White Level

- **Surface padding to prevent hard clipped edges:**
  - When rendering a blurred halo or shadow into an `IDCompositionSurface`, expand every side of the surface rect by at least:
    $$\text{pad} = \lceil 3 \cdot \sigma_{\text{blur}} + \tfrac{1}{2} w_{\text{stroke}} + \max(|\text{offset}_x|, |\text{offset}_y|) + 2 \rceil \text{ DIPs}$$
    *(e.g., $\sigma = 3.5$, $w_{\text{stroke}} = 2.6$, offset $= 1$ → pad $\ge 15$ DIPs per side, converted to physical pixels by DPI scale).* Otherwise `D2D1_BORDER_MODE_SOFT` clips abruptly against the surface bounds, creating a visible rectangular box seam around the text.
- **Premultiplied alpha match:**
  - Create DirectComposition surfaces with `DXGI_ALPHA_MODE_PREMULTIPLIED` and clear to `(0, 0, 0, 0)` inside `IDCompositionSurface::BeginDraw` before drawing. Direct2D natively blends in premultiplied alpha; mismatched alpha causes dark fringes around blurred halos and anti-aliased glyph edges.
  - Remember the exception: `D2D1_SHADOW_PROP_COLOR` takes **straight** alpha (never pre-multiply it yourself).
- **HDR / Advanced Color white-level contrast:**
  - Standard `DXGI_FORMAT_B8G8R8A8_UNORM` overlay surfaces are SDR-mapped by DWM using the user's Windows SDR white level.
  - If switching to HDR/scRGB surfaces (`DXGI_FORMAT_R16G16B16A16_FLOAT` with `DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709`, linear gamma 1.0, BT.709 primaries):
    - `1.0f` corresponds to **`D2D1_SCENE_REFERRED_SDR_WHITE_LEVEL` = `80.0f` nits**, **not** full panel peak brightness.
    - Query the active display's SDR paper-white setting via `QueryDisplayConfig` → `DISPLAYCONFIG_SDR_WHITE_LEVEL`:
      $$\text{SDRWhiteLevelNits} = \frac{\text{SDRWhiteLevel}}{1000.0} \times 80.0$$
      *(e.g., `1000` → 80 nits, `2000` → 160 nits, `3000` → 240 nits).*
    - Scale text fill linearly by `SDRWhiteLevelNits / 80.0` (e.g., ~2.0–3.0× for a 160–240 nit SDR white display) so white subtitles don't look muddy gray against bright HDR skies, **while leaving HDR highlights un-overpowered** and keeping outline luminance near `0.0`.
    - Also remember that linear-space (`G10`) blending reduces the effective contrast of translucent black scrims dramatically compared to sRGB blending (table in Section 2.3): **outlines matter even more in HDR** than in SDR.

**Primary sources:**
- `DISPLAYCONFIG_SDR_WHITE_LEVEL`: https://learn.microsoft.com/windows/win32/api/wingdi/ns-wingdi-displayconfig_sdr_white_level
- `IDCompositionSurface::BeginDraw` / `CreateSurface` pixel formats (`B8G8R8A8_UNORM`, `R16G16B16A16_FLOAT`): Microsoft Learn Win32 DirectComposition API (`dcomp.h`)
