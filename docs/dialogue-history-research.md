# Ambient Dialogue History Research

Primary-source findings for implementing a live, speaker-distinguishing **Ambient Dialogue History** side panel in **LeonidaSub** (`0.2.9`, GTA VI `1.0.2.1` / PE timestamp `1794606036`). Every claim traces back to repository source files, the installed LocalizationPlus `2026.12.7` database, or live runtime logs.

---

## 1. Dialogue Sources & Speaker Identity Metadata

### 1.1 Runtime Data per Ambient Speaker (`probe/npc.rs`, `probe/audio.rs`)
- `NpcState.speakers: FxHashMap<usize, Speaker>` (`crates/leonida-asi/src/probe/npc.rs:106-114`) tracks:
  - `cped: usize` — live `CPed*` pointer from `fn_resolve_ped_handle`.
  - `entity_id: u32` — folded 32-bit hash of `cped` (`fold_entity_id`, `npc.rs:556-563`).
  - `source: Source { audio_id: u32, speech: usize, ped: Option<Ped> }` (`audio_id` at `*(cped + 0x9C)`).
  - `head_position(cped, ped, verify_ped)` (`npc.rs:566-582`) — 3D world position of `SKEL_Head` (bone `218`).
  - `Instance { active: usize, player: usize, handle: u64, sound: Option<usize> }`.
  - `Keys { container, voice0, voice1, wave, context, take, duration_ms }` (`*(player + 0xA30)` + `SpeechSound` decoded in `crates/leonida-asi/src/probe/audio.rs:34-122`).
- Matched track types (`npc.rs:45-46`):
  - `Track::Npc(&'static str, usize)` → `NpcTrack` (`n`, `audio_id`, `title`, `original_name`, `duration_sec`, `cue_start`, `cue_len`).
  - `Track::Officer(Arc<PoliceTrack>)` → distinguishes nearby/on-foot officers from civilian pedestrians (`officer.ui_annotation` is cleared at `npc.rs:84`).

### 1.2 Production Database Ground Truth (`LocalizationPlus 2026.12.7`)

| Channel | Tracks | Cues | `subtitle_cue.speaker` | Useful Metadata |
| :--- | ---: | ---: | :--- | :--- |
| **NPC** (`npc/`) | 35,485 | 82,134 | **100% `NULL`** | `original_name`, `voice_hashes` (622 unique), `context_hash`, `take`, `bank`, `stream_id`, `container_hash`, `conversations.json` |
| **Radio** (`radio/`) | 5,109 | 33,728 | **100% `NULL`** | `station_name` (bank hash cache), `program_name`, `title` |
| **Police** (`police/`) | 1,112,690 | 1,112,704 | `'Central/heli dispatch'` (1,066,525), `''` (45,682 — officers), `'空中警用扩音'` (343 — heli), `'机场塔台'` (154 — ATC) | `police-metadata.sqlite` (`category`: `"dispatch_central"` vs `"police_radio"`) |
| **Music** (`music/`) | 798 | 32,132 | `NULL` | `station_name`, `title`, `artists` |

Key database discoveries:
1. **`npc/tracks.sqlite` `original_name` role prefixes** (`crates/leonida-db/src/npc.rs:41, 158-160`): `listening` (14,110), `blathering1` (8,063), `group` (4,236), `blathering2` (2,463), `phone` (2,076), `gang` (1,846), `dancer` (643), `dogwalker` (382), `homeless` (257), `beach` (247), `crime` (214), `elderly` (209), `bartender` (155), `worker` (72), `patrol` (45), `guard` (23).
2. **Do NOT infer speaker gender from `_male`/`_female` tokens** in `original_name`: 435 of 622 unique `voice_hashes` appear in BOTH `_male` and `_female` tracks (`only_M=0`, `only_F=14`, `BOTH=435`). Those tokens describe the conversation subject, not the speaker.
3. **`npc/conversations.json` is already bundled in every install** (`crates/leonida-pack/subtitles.json:82`, `scripts/installer_library.py:19`, detected via `NpcIndex.has_conversations_json` at `crates/leonida-db/src/npc.rs:49, 117`):
   - **118 topics** with `slots: [{ number, role: "INITIATOR" | "RESPONDER", contexts: [hex_ctx, ...] }]` (65 2-slot, 37 1-slot, 16 6–8-slot group topics).
   - Covers **30,873 of 35,485 NPC clips (87.0%)** across 216 unique context hashes.
4. **Multi-cue NPC tracks are the majority**: **21,558 of 34,552 tracks (62.4%)** contain 2–8 timed cues (`1`: 12,994; `2`: 6,617; `3`: 7,042; `4`: 5,367; `5`: 1,984; `6`: 458; `7`: 76; `8`: 14).
5. **Player ped (`Jason`/`Lucia`)**: `decode_nearby_peds` (`npc.rs:548`) excludes `player`, and `npc/tracks.sqlite` contains **0 tracks** matching `jason`, `lucia`, or `player` (all 35,485 are `npc_ambient`). Scripted player dialogue uses native GTA VI subtitles.

---

## 2. Deduplication & Culling Traps

1. **`Keys` churn at clip end** (verified in `LeonidaSub.probe.log:53-55`): `audio_36d45e000_17d57078` triggers `[M2_NPC_EXACT]` twice (`ch=0x000013CB t=4052ms`, then `ch=0x00000000 t=local`) as the sound handle finishes. **Never record history inside `on_lookup`.** Emit from `speaker.cue(&db.npc, now)` returning `(cue_idx, &SubtitleCue)`, keyed by `(cped, track_id, instance_handle, cue_idx)`.
2. **Existing culling points in `probe/npc.rs`**:
   - **Already polled in `self.npc.speakers`**: off-screen speakers (culled later in `project_speaker` at `npc.rs:601-603`) and speakers beyond `npc.max_simultaneous` (truncated later at `npc.rs:765`).
   - **Currently excluded before `self.npc.speakers`**: `require_line_of_sight` checks inside `discover_nearby` (`npc.rs:493-519`) skip `remember()` on LOS failure, and `poll_ped_speech` (`npc.rs:658-669`) exits early when `cfg.npc.display == ChannelDisplayMode::Off`. Both should be decoupled so history still captures nearby audible chatter behind crowds/obstacles or while floating captions are hidden.
3. **Police scanner dedup**: `police_playback.owns_speech(...)` (`probe/police.rs:73-82`, checked in `npc.rs:394-397`) already prevents scanner clips from double-entering the NPC channel.

---

## 3. Rendering Architecture & Measured Ultrawide HUD Bounds

- All 3 backends (`dcomp`, `single_swapchain`, `layered`) route main-HUD painting through **`crate::dcomp::draw_hud_layers`** (`crates/leonida-render/src/dcomp.rs:2466-2510`, called from `dcomp.rs:1918` and `layered.rs:344, 355`).
- Five integration seams mirror `HudSnapshot.settings`:
  1. `HudSnapshot.history: Option<HistoryPanelView>` (`crates/leonida-core/src/snapshot.rs:188-205`).
  2. `compute_hud_content_hash` (`crates/leonida-render/src/util.rs:124-184`) for zero-idle-cost event-driven redraws.
  3. `should_show_overlay` (`crates/leonida-render/src/host.rs:1291-1305`) so history stays visible even when subtitles are toggled off.
  4. `in_front` z-ordering (`dcomp.rs:1877` and `layered.rs:321`) so history renders above overhead captions and lyrics.
  5. `crate::history::draw(...)` inside `draw_hud_layers`.
- Direct2D primitives, `PushAxisAlignedClip`/`PopAxisAlignedClip`, `TextEngine::measure_layout`, and `DisplayColorInfo` (HDR FP16 / SDR BGRA8) are already available in `leonida-render`.
- **Measured `3440×1440` centered 16:9 HUD bounds** (from user's `Untitled.png`):
  - Health bars left edge: `x_min = 491`
  - Cash readout (`$266,789` / `$5,577`) right edge: `x_max = 2955`, bottom `y = 127`
  - Centered 16:9 width = `1440 × 16 / 9 = 2560` (`hud_left = 440`, `hud_right = 3000`, `edge_inset = 45 px` at 1440p = `33.75 px` at 1080p).

---

## 4. Input, Controller & Live Gameplay Behavior

- **Game stays live underneath open panels**: `Session::tick` (`crates/leonida-asi/src/lib.rs:475-491`) keeps polling probes every frame while `settings.open == true`, and `OverlayHost` stays click-through (`WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`).
- **Keyboard (`crates/leonida-asi/src/input.rs`, `crates/leonida-core/src/controls.rs`)**:
  - `on_keyboard` (`input.rs:95-146`) currently ignores `was_down != 0`; allow auto-repeat only for vertical scroll keys (`↑`, `↓`, `PageUp`, `PageDown`) while history is open.
  - Add `0xC0` (`` ` `` Backtick) to `Chord::label()` and `Chord::reserved()` in `controls.rs`.
  - `0xBF` (`/`) is already allowed by `Chord::reserved()`.
- **Controller (`crates/leonida-asi/src/controller.rs`)**:
  - Supports both XInput (`xinput1_4.dll` / `xinput9_1_0.dll`) and native Sony HID (DS4 v1/v2, DualSense, DualSense Edge over USB & Bluetooth).
  - Additional button bit mappings needed:
    - `Triangle`: XInput `0x8000` (`XINPUT_Y`), Sony HID `hat_and_face & 0x80`
    - `L3`: XInput `0x0040` (`XINPUT_LEFT_THUMB`), Sony HID `shoulder & 0x40`
    - `R3`: XInput `0x0080` (`XINPUT_RIGHT_THUMB`), Sony HID `shoulder & 0x80`
  - Polling currently sleeps `120 ms` and resets edge state when closed (`controller.rs:526-529`); lower closed-state poll to `~32 ms` (or detect `R3 + D-Pad Left/Right` chord cleanly) so the PS5 open/close combo works during live play.
- **Input suppression**: ViceHook ABI (`crates/leonida-vicehook/src/abi.rs:28-29, 53, 74`) already resolves optional `block_game_key(vk)` and required `block_game_input(what)` if selective suppression of active nav keys is needed while keeping movement free.
- **Pause handling**: `PauseWatch` (`crates/leonida-asi/src/lifetime.rs:82-104`) auto-hides the overlay if script fibers stall for `>= 270–360 ms`, and `hide_when_unfocused` hides on Alt-Tab.
