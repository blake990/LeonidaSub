# Next Session Plan

Handoff notes after shipping the Live Ambient Dialogue History (**Brief Glass**), Neon Sunset Blade menu redesign, 8 pedestrian caption styles, PlayStation controller support, occlusion fix, and English subtitle cleanup. This repo is a fork of [`Rakanrkk/LeonidaSub`](https://github.com/Rakanrkk/LeonidaSub). Keep responses to the user terse and in plain English (layman-friendly, no heavy jargon).

## Guardrails

- **Never modify upstream subtitle download lists:**
  - `crates/leonida-pack/subtitles.json`
  - `crates/leonida-setup/library.txt`
  - `scripts/pin_subtitles.py`
  - `scripts/installer_library.py`
- **Live plugin folder:** `C:\Users\blake\AppData\Local\larp-more-better\bin\plugins`
  - Close GTA VI (`larp.exe`) before overwriting `LeonidaSub.asi`.
  - Keep `device = "hardware"` in `LeonidaSub.toml`.

---

## Completed & Deployed (2026-12-26)

1. **Live Ambient Dialogue History (Concept 1 — Brief Glass)**
   - Specs & mockup: [`docs/dialogue-history-plan.md`](dialogue-history-plan.md), [`docs/dialogue-history-research.md`](dialogue-history-research.md), [`docs/assets/dialogue-history-concept-1.png`](assets/dialogue-history-concept-1.png).
   - Core state & grouping (`crates/leonida-core/src/history.rs`), `conversations.json` topic loader (`crates/leonida-db/src/npc.rs`), police speaker labels (`crates/leonida-db/src/police.rs`), clipboard copy & optional `LeonidaSub.dialogue.txt` logger (`crates/leonida-asi/src/history_io.rs`).
   - Direct2D **Brief Glass** renderer (`crates/leonida-render/src/history.rs`) strictly inside centered 16:9 HUD edges (flush at `x = 2955` on `3440×1440`, Left/Right toggle in Settings), white-sweep active tab (`All` / `Street` / `Radio` / `Police`), Clean Screenshot mode (`Tab` / `□`), enlarge/restore toggle (`/` / `L3`), copy (`C` / `△`), 200-entry memory cap, and PlayStation `R3 + D-Pad Left/Right` toggle combo.
   - Added `--history`, `--history-enlarged`, and `--history-clean` flags to `leonida-preview` and verified headless WARP renders at `3440×1440` and `1920×1080`.
   - `cargo clippy --workspace --all-targets -- -D warnings`: clean (0 warnings).
   - `cargo test --workspace`: all tests passed.
   - Deployed `target/release/LeonidaSub.dll` → `C:\Users\blake\AppData\Local\larp-more-better\bin\plugins\LeonidaSub.asi` (SHA-256 `A466518226B491C4FA329E08A305398CE1E52771395E108E8827852CBC88C01F`).

---

## Completed & Deployed (2026-12-25)

1. **Overhead Pedestrian Caption Improvements**
   - Layout solver (`crates/leonida-render/src/overhead.rs`, `dcomp.rs`): horizontal nudge before vertical stacking so side-by-side speakers stay at head height instead of jumping upward; wider horizontal separation (`overhead_layout_gap`); smooth offset gliding (`smooth_layout_offset`).
   - Speaker anchoring: pinned head dot with subtle angled tether/leader line whenever a caption shifts away from the speaker; solid dot/halo so bright glare never looks hollow.
   - Readability: fuller radial ink mist without edge clipping (`mist_radii`), subtle crisp dark outline on dark styles, bumped default backdrop opacity (`0.78`).
   - Occlusion fix (`crates/leonida-asi/src/probe/npc.rs`): tightened player capsule (`radius = 0.28m`, `z = -0.15..+0.82m`) so speakers off to the shoulder stay full brightness; added `npc.blocked_opacity` (default `0.75`, adjustable `0%–100%` in `5%` steps).
   - English text cleanup (`crates/leonida-core/src/text_fix.rs`): restores missing apostrophes (`There s` → `There's`, `don t` → `don't`, etc.) and capitalizes sentence starts (`no, no, no.` → `No, no, no.`) on load across NPC, radio, police, and lyrics without touching downloaded files.

2. **8 Selectable Pedestrian Styles** (`npc.style`, default `offset_callout`)
   - `OffsetCallout` (default), `Mist`, `Pill` (Frosted Pill), `LightBubble`, `AccentTag` (cycles coral/amber/sky/mint per speaker), `BottomStrip`, `NativeBar`, `WarmSand`.

3. **Neon Sunset Blade Settings Menu** (`crates/leonida-render/src/settings.rs`, `crates/leonida-core/src/panel.rs`, `i18n.rs`)
   - Frosted dark-glass split layout with coral-to-violet top hairline, minimal row icons, inline switches/sliders/selectors, disabled dimming when master switches are off, **Saved** / warning badge, and plain-English description on the right.
   - Live style preview over the user's cleaned scene image (`crates/leonida-render/assets/preview_bg.jpg`, decoded via WIC).
   - Updated keyboard controls: `↑/↓` select, `←/→` change, `Q/E` tabs, `Enter`/`Space` toggle/set, `R` twice reset defaults, `Esc` close, `\` open/close.
   - Dual PlayStation controller support (`crates/leonida-asi/src/controller.rs`): native DualSense/DualShock 4 USB & Bluetooth HID **plus** XInput (DS4Windows / Steam Input). Controls: `D-Pad ↑/↓` select, `D-Pad ←/→` change, `×` forward/toggle, `□` back, `L1/R1` tabs, `○` close. Auto-switches footer hints between keyboard and PlayStation glyphs.

4. **Verification & Deploy**
   - `cargo clippy --workspace --all-targets -- -D warnings`: clean (0 warnings).
   - `cargo test --workspace`: all tests passed (including 720p/1080p/4K panel pixel checks, controller report decoding, text fixes, and occlusion tests).
   - `cargo build --release --workspace`: succeeded.
   - `leonida-preview.exe --smoke` (`dcomp` and `layered` at `3440×1438`): clean exit.
   - Deployed `target/release/LeonidaSub.dll` → `C:\Users\blake\AppData\Local\larp-more-better\bin\plugins\LeonidaSub.asi` (SHA-256 `D675A3ABD8128F8706B7AAF8AB61AAA88EDC8CEA82E7FADC5640837D8F545092`).

---

## Follow-ups for Next Session

- In-game testing of the new **Ambient Dialogue History** panel (open/close with `` ` `` and `R3 + D-Pad Left/Right`, enlarge/restore with `/` and `L3`, tabs, scrolling, Clean Screenshot mode, Copy, and optional `LeonidaSub.dialogue.txt` logging).
- In-game testing of the **Neon Sunset Blade** menu, all 8 styles (especially **Offset Callout**), **Blocked Visibility** (`75%` default), and PlayStation controller navigation (both native HID and Steam Input / DS4Windows if used).
- Optional: swap `crates/leonida-render/assets/preview_bg.jpg` for a cafe-table image once image generation quota resets (or if the user supplies one).
- Optional: update `scripts/smoke_asi.py` settings key sequence to use the new `Q/E`, `↑/↓`, `←/→`, `Enter`, `Esc` bindings and recapture the PNG screenshots under `docs/assets/settings-en-*.png`.
- Optional: check if `Q/E` or arrow keys trigger in-game actions while the menu is open (add input suppression if needed).
- Optional: deeper motion tuning / `DCompositionWaitForCompositorClock` pacing if any subtle jitter remains in live footage.
