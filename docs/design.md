# Playback and rendering


LeonidaSub runs as a Windows x64 ViceHook plugin. It matches audio playback state to a local GameSub database. The ASI does not record desktop audio or contact a server. The separate pack utility accesses GitHub when the player requests a download or update.

## From a sound to the screen

```mermaid
flowchart LR
    game[Game playback] --> hook[ViceHook script]
    pack[(Local SQLite)] --> lookup[Channel indexes]
    hook --> lookup
    lookup --> frame[HUD snapshot]
    frame --> captions[Radio and dispatch]
    frame --> people[Pedestrian text]
    frame --> music[Lyrics]
    captions --> dcomp[DirectComposition]
    people --> dcomp
    music --> dcomp
```

| Source | Match | What reaches the screen |
| --- | --- | --- |
| [Car radio](../crates/leonida-asi/src/probe.rs) | Station, current slot, entry hash or stream ID. A unique duration can resolve some remaining tracks. | The playing cue or the active song's lyric window. A late ID invalidates the previous match even when the player object is reused. |
| [Ambient speech](../crates/leonida-asi/src/probe/npc.rs) | Match the active sound instance and its audio identifiers. Ignore ambiguous tracks. | Time the cue and project the speaker each frame. The nearby-pedestrian fallback can check line of sight when a native entity handle exists. The spatial grid alone cannot. |
| [Dispatch](../crates/leonida-asi/src/probe/police.rs) | Match the scanner phrase and sound instance, then wait for playback to advance. Use duration to resolve shared IDs. | Audio progress selects the caption. A report updates [pursuit details](../crates/leonida-db/src/police_fsm.rs) once. Major events have their own timer. |

At zero stars, Auto [checks scanner receivers](../crates/leonida-asi/src/probe/police/receiver.rs) in the vehicle and pedestrian pools. Mix bindings identify candidate paths. Each sound must have a current handle, an active owner and a running request. The foreground sound owner must match the vehicle identified through the player’s `CPed`. A missing player or vehicle pointer rules out foreground reception only. For a spatial receiver on a vehicle or another pedestrian, the nearest active listener must be within its configured range (`distance² ≤ max²`).

## Display rules

The [radio renderer](../crates/leonida-render/src/radio.rs) measures both channels with DirectWrite. It uses the same outlines, line spacing and speaker tint above and below the game's dialogue. Long captions wrap, then scale to the available height. At a reference height of 1080 pixels the plugin leaves rows 942 through 1009 untouched by both broadcasts. It does not read the game's dialogue text or its exact bounding rectangle.

The [board](../crates/leonida-render/src/police.rs) measures each row before placement. Its left side starts below the top 15.5% of the screen. Right-side anchors start below 26%. The panel and event strip end by 69% of screen height, or 65.5% for `above_minimap`. A right-side board moves to the corresponding left edge while the [lyrics panel](../crates/leonida-render/src/lyrics.rs) is visible. These margins target the standard HUD. They are fixed proportions, so custom HUDs may need another anchor.

[DirectComposition](../crates/leonida-render/src/dcomp.rs) uses a swapchain-free `IDCompositionDesktopDevice` with separate visuals for lyrics, overhead captions and the sparse `IDCompositionVirtualSurface` HUD (which detaches and trims when empty). The HUD redraws only on visible content, viewport or configuration changes. The text engine selects available English fonts (`Segoe UI` fallback) or a configured font file. SDR and HDR display paths are separate, and `render.device` defaults to display-matched `hardware` GPU (with an optional `warp` CPU software fallback).

[Overhead pedestrian captions](../crates/leonida-render/src/overhead.rs) default to **Offset Callout** (`npc.style = "offset_callout"`) with 8 selectable styles (`offset_callout`, `mist`, `pill`, `light_bubble`, `accent_tag`, `bottom_strip`, `native_bar`, and `warm_sand`), configurable `npc.background_opacity` (default `0.78`), and `npc.blocked_opacity` (default `0.75`) for when the player's body stands directly between the camera and speaker. Side-by-side speakers nudge horizontally before stacking vertically, with smooth offset gliding and an angled leader line whenever a caption shifts away from the pinned head dot. Loaded subtitle text passes through [English text cleanup](../crates/leonida-core/src/text_fix.rs) to restore missing apostrophes and sentence capitalization without editing downloaded database files.

The **Ambient Dialogue History** panel ([state](../crates/leonida-core/src/history.rs), [renderer](../crates/leonida-render/src/history.rs), [clipboard/log I/O](../crates/leonida-asi/src/history_io.rs)) uses the **Brief Glass** plum frosted-glass style docked strictly inside the centered 16:9 HUD edges (right edge at `x = 2955` on `3440×1440`, configurable Left/Right in Settings). It records street, radio, and police lines even when floating captions are hidden or behind obstacles, groups related street lines via `npc/conversations.json` topics and proximity/time clustering, isolates phone calls, merges multi-cue lines in-place, keeps 200 entries in memory, supports an enlarge toggle (`/` or `L3`), Clean Screenshot mode (`Tab` or `□`), clipboard copy (`C` or `△`), and optional `LeonidaSub.dialogue.txt` logging (off by default).

The [settings panel](../crates/leonida-render/src/settings.rs) uses the **Neon Sunset Blade** frosted dark-glass split layout with a live style preview over an embedded scene image and plain-English descriptions. Both panels support keyboard navigation and PlayStation controllers (native DualShock 4 / DualSense HID and XInput) via [controller.rs](../crates/leonida-asi/src/controller.rs).

[Safe memory reads](../crates/leonida-vicehook/src/memory.rs) use a single shared sorted-interval region cache across all script-pool worker threads (60 s TTL for large/read-only regions, 30 s for small read-write regions) backed by Windows x64 SEH fault guarding that invalidates stale entries automatically.

## Lifetime and compatibility

The script resolves ViceHook exports dynamically. There are 19 required exports. `gameInView` is optional. In its absence the overlay can still check the target game window and foreground state. This ABI check is separate from the 22 runtime signatures used to resolve **25 game addresses** on the tested game build. See the [build notes](m0-offsets.md) for addresses and test commands.

- The [loader](../crates/leonida-asi/src/loader.rs) opens immutable read-only SQLite databases on a worker with a retained module reference, reading only the original English `src` column (`en`, falling back to `zh-Hans` or the first valid pack per channel). It accepts the latest requested source, and a failed replacement leaves the active database in use.
- The [overlay host](../crates/leonida-render/src/host.rs) uses an unowned topmost click-through popup window driven by `MsgWaitForMultipleObjectsEx` and `SetWinEventHook` (no cross-thread window ownership). It reacts to visibility, resize and target replacement, detaching and trimming its visual tree immediately on hide/Alt-Tab and debouncing device recreation by 500 ms. Menus, focus loss, a false `gameInView` result or a paused-script watchdog hide the overlay.
- [Fiber-local cleanup](../crates/leonida-asi/src/lifetime.rs) releases the active session on script deletion. Workers finish independently. A second loaded copy cannot register a second active session.

## In-game settings on main

The [settings panel](settings.md) shares the HUD surface. It stays usable with subtitles hidden or fully transparent. The [ViceHook callback](../crates/leonida-asi/src/input.rs) queues key presses for the script thread without activating a window. It checks focus, text input, modifiers and key repeats. Focus loss closes the panel. A paused script discards pending input when it resumes.

The [configuration watcher](../crates/leonida-core/src/config.rs) validates edits, updates only changed fields and checks for outside edits before replacing the file. Invalid reloads leave the active settings in place. The [interface catalog](../crates/leonida-core/src/i18n.rs) provides English-only menu labels, and unknown legacy keys in older `LeonidaSub.toml` files are ignored cleanly.

## Verification

[Build instructions](../CONTRIBUTING.md) cover synthetic input and the standalone preview. [Pixel tests](../crates/leonida-asi/src/probe/police_tests/pixels.rs) read back the Direct2D surface via WARP. [ASI integration tests](../scripts/smoke_asi.py) load the actual binary with two versions of a test ABI on a private Windows desktop. The fixtures exercise 12 audio addresses (`anchors=12/25`). Live startup and [dispatch checks](police.md) cover the game itself.

[From playback to captions](m0-analysis.md) · [Dispatch and display checks](police.md) · [Release process](releasing.md) · [GameSub / LocalizationPlus and GameSub Overlay credits](../NOTICE.md#english)
