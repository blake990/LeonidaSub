# Live Ambient Dialogue History — Implementation Plan (Concept 1: Brief Glass)

Complete design and build checklist for adding a live, speaker-distinguishing **Ambient Dialogue History** side panel to **LeonidaSub**.

- **Approved Visual Reference:** [dialogue-history-concept-1.png](assets/dialogue-history-concept-1.png) (**Concept 1 — Brief Glass**)
- **Primary-Source Research:** [dialogue-history-research.md](dialogue-history-research.md)

---

## 1. Approved Design Spec

### 1.1 Visual Style ("Brief Glass")
- **Plum-to-dusk-magenta translucent glass frame** (direct organic adaptation of GTA 6's official pause-menu Brief screen):
  - Outer panel fill: `linear-gradient(160deg, rgba(50, 21, 66, 0.89) 0%, rgba(82, 30, 88, 0.87) 60%, rgba(62, 24, 72, 0.90) 100%)` (scaled by `history.background_opacity`).
  - `12px` rounded corners (at reference scale), `1px` soft pink-white border (`rgba(255, 224, 246, 0.19)`), soft drop shadow, and subtle top inner highlight (`rgba(255, 255, 255, 0.12)`).
- **Dark plum header bar**:
  - Background: `rgba(24, 10, 34, 0.82)` with `1px` bottom rule (`rgba(255, 220, 246, 0.14)`).
  - Title: `AMBIENT BRIEF` + mint `● LIVE` pill badge (or rose `PAUSED · +N` badge when scrolled up) + brief `"Copied"` toast badge (1.8 s).
  - 4-column Brief-style tabs (`ALL` | `STREET` | `RADIO` | `POLICE`):
    - Inactive tabs: muted lavender text with subtle bottom hairline.
    - Active tab: GTA 6 Brief's **white-to-transparent sweep highlight** (`rgba(255, 255, 255, 0.96)` → `rgba(244, 210, 238, 0.72)` → `rgba(232, 121, 208, 0.16)`), dark plum text (`#240F30`), and `2px` pink bottom edge (`#F48FD8`).
- **Inner Conversation Cards**:
  - Deeper plum translucent containers (`rgba(18, 7, 26, 0.44)`, `8px` radius, `1px` border `rgba(255, 220, 246, 0.10)`; active live card slightly richer `rgba(20, 8, 30, 0.54)` with `rgba(244, 143, 216, 0.24)` border).
  - Subtle header row inside each card separated by a delicate horizontal divider (`rgba(255, 230, 250, 0.11)`): e.g. `STREET · 1m ago`, `PHONE CALL · 35s ago`, `STREET · LIVE`, `RADIO · Coast FM`, `POLICE · 10s ago`.
- **Utterance Rows (Inline Brief Format)**:
  - Bold colored speaker name with colon (`Stranger 1:`, `Officer:`, `Caller:`) followed inline by crisp white `#F6F3FA` wrapped dialogue with subtle dark drop shadow (`1px` offset) — matching `Jason:` / `Stranger:` in GTA 6's Brief screen.
- **Scrollbar & Footer (Normal Mode)**:
  - Slim `5px` scrollbar track with pink-to-gold gradient thumb when scrollable.
  - Dark plum footer bar (`rgba(22, 9, 32, 0.86)`) with `1px` top rule (`rgba(255, 220, 246, 0.12)`) and dynamic Keyboard / PS5 controller glyphs.
- **Clean Screenshot Mode (`Tab` or `□`)**:
  - Hides header bar, tabs, scrollbar, and footer completely.
  - Renders only the plum glass frame and grouped inner conversation cards with inline colored speaker dialogue — ready to snip and share.

### 1.2 Centered 16:9 HUD Safe-Zone & Enlarge Toggle (`/` or `L3`)
Hard rule: on ultrawide displays (e.g., **3440×1440**), the panel MUST remain strictly inside the centered 16:9 HUD edges (flush with the `$266,789` cash readout at `x = 2955` on the right and health bars at `x = 491` on the left).

```rust
let base_scale = (height / 1080.0).max(0.5);
let ref_scale = base_scale * ui_scale;
let hud_w = width.min(height * (16.0 / 9.0));
let hud_left = (width - hud_w) * 0.5;
let hud_right = hud_left + hud_w;
let edge_inset = 33.75 * base_scale; // 45px at 1440p -> right edge at x = 2955 on 3440x1440

let (panel_w, top, bottom) = if view.enlarged {
    // Enlarged mode (toggled by `/` or PS5 `L3`, expands inward while staying inside 16:9 bounds)
    let w = (720.0 * ref_scale).min(hud_w * 0.42);       // ~960px at 1440p
    let t = (height * 0.105).max(114.0 * base_scale);    // ~151px at 1440p
    let b = height - (height * 0.135).max(146.0 * base_scale); // ~1245px at 1440p
    (w, t, b)
} else {
    // Normal mode (matches Concept 1 hero proportions)
    let w = (435.0 * ref_scale).min(hud_w * 0.25);       // ~580px at 1440p
    let t = (height * 0.119).max(128.0 * base_scale);    // ~172px at 1440p
    let b = height - (height * 0.1875).max(202.0 * base_scale); // ~1170px at 1440p
    (w, t, b)
};

let x = match view.side {
    HistorySide::Right => hud_right - edge_inset - panel_w,
    HistorySide::Left  => hud_left + edge_inset,
};
```

Pressing **`/`** or **`L3`** toggles `enlarged` on/off, returning cleanly to the original size on the second press. In enlarged mode, bump line padding and text scale slightly (`~1.08×`) so long conversations read effortlessly and produce sharp wide screenshots.

### 1.3 Controls

| Action | Keyboard | PS5 Controller (DS4/DualSense/XInput) |
| --- | --- | --- |
| Open / Close | `` ` `` (`0xC0`, rebindable) | `R3 + D-Pad Left` or `R3 + D-Pad Right` |
| Close | `` ` `` or `Esc` | `○` (Circle) |
| **Enlarge / Restore Size** | **`/` (`0xBF`)** | **`L3`** |
| Scroll | `↑` / `↓` (hold to repeat), `PageUp` / `PageDown` | `D-Pad Up` / `Down` |
| Jump to Live / Auto-follow | `End` | `×` (Cross) |
| Switch Tab (`All` / `Street` / `Radio` / `Police`) | `Q` / `E` or `←` / `→` | `L1` / `R1` |
| Clean Screenshot Mode | `Tab` | `□` (Square) |
| Copy Active Conversation | `C` | `△` (Triangle) |

### 1.4 Conversation Grouping, Multi-Cue Merging & Speaker Labels
- **Channels**: `Street` (NPCs + nearby officers), `Radio` (car radio hosts/shows/ads), `Police` (police scanner).
- **Topic linkage (`npc/conversations.json`)**: Load only the `topics` array (118 topics, sub-ms startup) into `NpcIndex.context_topics: FxHashMap<u32, Vec<TopicRef>>`.
- **Grouping rules**:
  1. `original_name.starts_with("phone_")` → isolate in that speaker's solo phone call thread (15 s window).
  2. Matching `topic_id` + `<= 8.0 m` centroid distance + `<= 14 s` idle → attach to that conversation group.
  3. Fallback without topic match: nearest open `Street` group within `<= 5.5 m` + `<= 14 s` idle.
  4. Radio lines group by `(station_name, program_name)` within `25 s`; Police scanner calls group within `20 s`.
  5. Player teleport (`> 50 m`) seals all active groups.
- **Speaker identity & reuse guard**: Key by `(cped, audio_id, voice_hash)`. If the same `cped` shows a different `audio_id` or `voice_hash`, jumps `> 15 m`, or is silent `> 45 s`, allocate a new speaker label in the group.
- **Multi-cue live merge**: When `(cped, track_id, instance_handle)` advances from `cue_idx` to `cue_idx + 1`, append the new text into the existing utterance bubble in-place (never duplicate on `Keys` churn).
- **Speaker labels & colors**:
  - Known roles: `Officer`, `Dispatch`, `Officer (Radio)`, `Heli`, `Air Traffic`, `Bartender`, `Dog Walker`, `Dancer`, `Gang Member`, `Guard`, `Worker`, `Elder`, `Homeless`, `Caller`, Car Radio station/program name.
  - Everyday pedestrians: `Stranger 1`, `Stranger 2`, `Stranger 3` (resets per conversation group).
  - Never infer gender from `_male`/`_female` tokens in `original_name`.
  - Palette: Gold `#F4C860`, Orchid Pink `#E879D0`, Vice Sky `#68C3F8`, Mint Aqua `#65D8B5`, Coral `#FF8368`, Lavender `#B698FF`; Officers/Dispatch `#74B9FF`; Radio `#F7B955`.

### 1.5 Storage & Settings
- In-memory ring buffer: `history.max_entries` (default `200`, clamped `20..=1000`), fresh on each game launch.
- Optional text log file: `history.save_to_file = false` (default). When enabled, appends readable timestamped lines to `LeonidaSub.dialogue.txt` next to `LeonidaSub.asi`.
- Settings panel additions (no extra tab):
  - **Subtitles** tab: `Dialogue History` (On/Off), `History Side` (`Right` / `Left`), `Save History Log` (On/Off).
  - **Controls** tab: `Dialogue History` keybind (`Action::History`, default `` ` ``).

---

## 2. File-by-File Implementation Checklist

### Stage A — `crates/leonida-db`
1. **`src/npc.rs`**:
   - Add `TopicRole`, `TopicRef`, and `context_topics: FxHashMap<u32, Vec<TopicRef>>` parsed from `npc/conversations.json` (`topics` array only).
   - Add `topics_for_context(&self, ctx_hash: u32) -> &[TopicRef]`.
   - Add `cue_with_index_at(&self, track: &NpcTrack, elapsed_sec: f32) -> Option<(usize, &SubtitleCue)>`.
   - Add `NpcTrack::speaker_role_hint(&self) -> Option<&'static str>` (ignoring `_male`/`_female`).
2. **`src/police.rs`**:
   - Add `PoliceTrack::history_speaker_label(&self, cue: &SubtitleCue) -> &'static str` (`"Heli"`, `"Air Traffic"`, `"Dispatch"`, `"Officer (Radio)"`).

### Stage B — `crates/leonida-core`
3. **`src/history.rs` [NEW]**:
   - Domain types: `HistoryChannel`, `HistoryTab`, `HistorySide`, `HistoryAction`, `SpeechObservation`, `DialogueUtterance`, `HistoryGroupView`, `HistoryPanelView`.
   - `DialogueHistory` state machine: ring buffer, `ConversationGrouper`, per-group speaker labeling/colors, multi-cue live merge, dedup, `open`, `enlarged`, `clean_mode`, `auto_follow`, `scroll_offset_entries`, `unseen_while_scrolled`, `using_controller`, `toast`.
   - `keyboard_input(key, cfg)` (incl. `/` enlarge toggle, `` ` ``/Esc close, `↑/↓/PageUp/PageDown` scroll, `End` live, `Q/E/←/→` tabs, `Tab` clean mode, `C` copy).
   - `controller_input(btn, cfg)` (incl. `L3` enlarge toggle, `R3 + D-Pad Left/Right` toggle combo, `D-Pad` scroll, `×` live, `L1/R1` tabs, `□` clean mode, `△` copy, `○` close).
   - `view(&self, cfg) -> HistoryPanelView` (visible window only, `Hash`-able).
4. **`src/config.rs`**:
   - Add `HistorySide` (`Right` default, `Left`) and `HistoryConfig` (`enabled`, `side`, `max_entries`, `save_to_file`, `background_opacity`).
   - Add `pub history: HistoryConfig` to `LeonidaConfig`.
   - Add `history_vk` (default `0xC0`) and `history_mods` (default `0`) to `HotkeysConfig`.
   - Wire into `ConfigWatcher::persist` and backward-compat conflict handling in `LeonidaConfig::parse`.
5. **`src/controls.rs`**:
   - Add `Action::History` to `Action` / `ACTIONS`.
   - Add `0xC0 => "`"` to `Chord::label()` and allow `0xC0` in `Chord::reserved()`.
6. **`src/panel.rs` & `src/i18n.rs`**:
   - Add `Triangle`, `L3`, and `ToggleHistoryCombo` to `ControllerButton`.
   - Add Settings rows (`Dialogue History`, `History Side`, `Save History Log`, `Binding(Action::History)`).
   - Add ASCII English labels to `i18n.rs`.
7. **`src/snapshot.rs`**:
   - Add `#[serde(skip)] pub history: Option<crate::history::HistoryPanelView>` to `HudSnapshot`.

### Stage C — `crates/leonida-asi`
8. **`src/probe/npc.rs`**:
   - Poll nearby speakers when `cfg.npc.display != Off || cfg.history.enabled`.
   - Defer `require_line_of_sight` filtering to `project_speaker` only (keep calling `self.npc.remember` for nearby speakers).
   - Return `(cue_idx, &SubtitleCue)` from `Speaker::cue`; emit `SpeechObservation` into `DialogueHistory` (never from `on_lookup`).
   - Call `history.on_scene_break()` on `> 50 m` teleport.
9. **`src/probe.rs` & `src/probe/police.rs`**:
   - Record car radio hits (deduped by `(track_idx, cue.start_sec.to_bits())`) and police scanner hits (deduped by `(clip_id, cue.start_sec.to_bits())` with `PoliceTrack::history_speaker_label`).
10. **`src/controller.rs`**:
    - Decode `Triangle`, `L3`, and `R3` in both XInput and Sony HID (DS4/DualSense USB & BT).
    - Detect `R3 + D-Pad Left` / `R3 + D-Pad Right` edge-triggered combo even when closed (poll every `~32 ms` when closed, `16 ms` when open).
    - Keep regular nav buttons queued only when a panel (`settings.open || history.open`) is open.
11. **`src/input.rs`**:
    - Track `history_open: bool` alongside `panel_open`.
    - Allow `was_down != 0` auto-repeat only for `VK_UP`, `VK_DOWN`, `VK_PRIOR`, `VK_NEXT` while `history_open == true`.
12. **`src/lib.rs`**:
    - Hold `history: DialogueHistory` and optional `DialogueFileLogger` on `Session`.
    - Enforce mutual exclusion between `settings.open` and `history.open`.
    - Wire Win32 UTF-16 clipboard writer for `HistoryAction::CopyText(text)`.
    - Optionally call `vh.block_game_key(vk)` for active history nav keys if exported.
    - Keep overlay alive when `history.open`, and set `current_snap.history = self.history.open.then(|| self.history.view(&self.cfg))`.

### Stage D — `crates/leonida-render`
13. **`src/history.rs` [NEW]**:
    - Implement Concept 1 (**Brief Glass**) Direct2D renderer matching `docs/assets/dialogue-history-concept-1.png`:
      - Plum-to-dusk-magenta translucent glass frame (`12px` radius, `1px` soft pink-white border, drop shadow).
      - Dark plum header bar + 4-column Brief-style tabs with white-to-transparent sweep active highlight (hidden in Clean Screenshot mode).
      - Deeper plum inner conversation cards with header dividers and inline bold colored `Speaker:` + crisp white wrapped dialogue with soft drop shadow.
      - Slim `5px` scrollbar with pink-to-gold gradient thumb (hidden in Clean Screenshot mode).
      - Dark plum footer bar with dynamic keyboard / PS5 glyphs (`[`]` / `○`, `↑↓` / `D-Pad`, `Q/E` / `L1/R1`, `/` / `L3` Size, `Tab` / `□` Clean, `C` / `△` Copy; hidden in Clean Screenshot mode).
      - Exact centered 16:9 safe-zone layout for Normal & Enlarged sizes.
14. **`src/lib.rs`, `src/dcomp.rs`, `src/layered.rs`, `src/host.rs`, `src/util.rs`**:
    - Register `mod history;`.
    - Call `crate::history::draw(...)` in `draw_hud_layers` (even when `!snap.visible`).
    - Include `snapshot.history.is_some()` in `in_front` (`dcomp.rs`, `layered.rs`) and `should_show_overlay` (`host.rs`).
    - Hash `snap.history` (+ `cfg.history.background_opacity`, `cfg.render.ui_scale`) in `compute_hud_content_hash`.
15. **`src/bin/leonida-preview.rs`**:
    - Add `--history`, `--history-enlarged`, and `--history-clean` flags with realistic sample conversations (matching the mockup content).

### Stage E — Config & Docs
16. Update `LeonidaSub.example.toml` with `[history]` and `hotkeys.history_vk` / `hotkeys.history_mods`.
17. Update `docs/settings.md` and `README.md` hotkeys table once implemented.

---

## 3. Verification Plan

1. **Automated checks**:
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace`
   - New unit tests:
     - `leonida-db`: `conversations.json` topic loader, `speaker_role_hint`, `history_speaker_label`.
     - `leonida-core`: multi-cue merge, `Keys` churn dedup, overlapping topic grouping, solo phone call isolation, `CPed` reuse guard, ring buffer cap, scroll/auto-follow/unseen counter, `enlarged` toggle, `clean_mode`, clipboard format, Backtick `0xC0` binding/conflicts.
     - `leonida-asi`: XInput + DS4/DualSense USB & BT decoding for `Triangle`, `L3`, `R3`, and `R3 + D-Pad Left/Right` edge-trigger combo.
2. **Visual verification**:
   - Headless WARP PNG render tests at `3440×1440` and `1920×1080` for **Normal**, **Enlarged**, and **Clean Screenshot** modes (plus Left side check).
   - Compare against [dialogue-history-concept-1.png](assets/dialogue-history-concept-1.png) to confirm safe-zone alignment (`x <= 2955` at 3440×1440), contrast, active tab sweep, card borders, and wrapping.
   - Smoke check `leonida-preview.exe --history`.
3. **Build & deploy**:
   - `cargo build --release -p leonida-asi`
   - Close `larp.exe`, copy `target/release/LeonidaSub.dll` → `C:\Users\blake\AppData\Local\larp-more-better\bin\plugins\LeonidaSub.asi`.
   - In-game test at `3440×1440`: open/close with `` ` `` and `R3 + D-Pad Left/Right`, enlarge/restore with `/` and `L3`, scroll live conversations, switch tabs, toggle Clean mode (`Tab`/`□`), copy (`C`/`△`), verify optional `LeonidaSub.dialogue.txt` logging.

---

## 4. Guardrails
- **Never modify upstream subtitle download lists**: `crates/leonida-pack/subtitles.json`, `crates/leonida-setup/library.txt`, `scripts/pin_subtitles.py`, `scripts/installer_library.py`.
- Keep `device = "hardware"` in live `LeonidaSub.toml`.
- Keep all responses to the user terse, succinct, and in plain English.
