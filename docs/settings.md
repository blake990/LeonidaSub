# In-game settings


The panel requires v0.2.0 or later. [Upgrade from an earlier version](../README.md#updating-and-removal) to keep your existing settings. On v0.1.6, edit `LeonidaSub.toml` beside the ASI to save preferences.

## Subtitles

Press `\` to open or close settings, even with subtitles hidden. The redesigned **Neon Sunset Blade** panel shows a live style preview and a short plain-English description for whichever setting is highlighted.

### Navigation (Keyboard & PlayStation Controller)

| Action | Keyboard | PlayStation Controller |
| --- | --- | --- |
| Open / close settings | `\` (`Esc` also closes) | `○` closes |
| Switch tabs | `Q` / `E` | `L1` / `R1` |
| Select row | `↑` / `↓` | `D-Pad Up` / `Down` |
| Adjust value / cycle choice | `←` / `→` | `D-Pad Left` / `Right` (`×` forward, `□` back) |
| Toggle / assign key | `Enter` or `Space` | `×` |
| Reset all defaults | Press `R` twice to confirm | Select **Reset Defaults**, press `×` twice |

PlayStation controllers work over native USB/Bluetooth (DualSense / DualShock 4) as well as through DS4Windows or Steam Input (XInput). Footer button hints switch automatically between keyboard keys and PlayStation icons.

![Subtitles page showing channel toggles and pedestrian style/backdrop controls](assets/settings-en-subtitles.png)

- Toggle **Show Subtitles** or each individual channel **On** or **Off**. Turning **Police Dispatch** off also hides the board and event banner and dims dependent options.
- Choose **Pedestrian Style** from 8 styles:
  - **Offset Callout** (`offset_callout`, default) — sleek dark pill with a thin angled leader line and head dot.
  - **Ink Mist** (`mist`) — feathered radial dark haze with warm cream text and floating head dot.
  - **Frosted Pill** (`pill`) — translucent dark capsule with a subtle top sheen and downward tail.
  - **Light Bubble** (`light_bubble`) — warm ivory rounded bubble with dark charcoal text.
  - **Left Accent Tag** (`accent_tag`) — dark slate card with a speaker-colored left stripe (coral, amber, sky, mint).
  - **Bottom-Line Strip** (`bottom_strip`) — subtle fading dark ribbon with a tapered warm-gold underline and pointer notch.
  - **Native Game Bar** (`native_bar`) — compact dark charcoal bar matching GTA VI's native subtitle look.
  - **Warm Sand Pill** (`warm_sand`) — matte sand-tinted pill with dark espresso text.
- Adjust **Backdrop Opacity** from **0%** (floating text only) to **100%** (solid backdrop) in **5%** steps. Default is **78%**.
- Adjust **Blocked Visibility** from **0%** (hide) to **100%** (never fade) in **5%** steps. Default is **75%** — gently dims captions only when your character stands directly between the camera and the speaker.
- **Dialogue History** enables the live **Ambient Brief** side panel (default **On**). Choose **History Side** (**Right** or **Left**, always staying inside the centered 16:9 HUD edges) and optionally turn on **Save History Log** (default **Off**) to append finalized lines to `LeonidaSub.dialogue.txt`.

## Ambient Dialogue History (Brief Glass)

Press `` ` `` (backtick) or **R3 + D-Pad Left/Right** on a PlayStation controller to open or close the live dialogue history panel. It groups nearby street conversations, phone calls, car radio lines, and police radio calls into compact cards with bold colored speaker names.

| Action | Keyboard | PlayStation Controller |
| --- | --- | --- |
| Open / close | `` ` `` (rebindable) or `Esc` | `R3 + D-Pad Left/Right` (`○` closes) |
| Enlarge / restore size | `/` | `L3` |
| Scroll history | `↑` / `↓` (hold to repeat), `PageUp` / `PageDown` | `D-Pad Up` / `Down` |
| Jump to live | `End` | `×` |
| Switch tab (`All` / `Street` / `Radio` / `Police`) | `Q` / `E` or `←` / `→` | `L1` / `R1` |
| Clean screenshot mode | `Tab` | `□` |
| Copy active conversation | `C` | `△` |

## Appearance

On [Appearance](assets/settings-en-appearance.png), choose the subtitle size for car radio and police dispatch. Pedestrian captions can use the same size and have their own scale control. You can also adjust the overall scale, outline, opacity and number of lyric lines, and show the song title and artist.

## Police

On [Police](assets/settings-en-police.png), switch dispatch captions, the tactical board and the event banner on or off independently. **Caption trigger** controls which calls get captions.

| Mode | When captions appear |
| --- | --- |
| Auto `auto` | All recognized calls while wanted. At zero stars, foreground radio audio must come from the vehicle you occupy. Getting in a vehicle alone is insufficient. A nearby spatial receiver on another person or vehicle can trigger captions independently. |
| When wanted `wanted_only` | Only while you have wanted stars. |
| Always `always` | All recognized calls, including background calls you may not hear. |

Choose the board position, banner duration and intel lifetime. **Keep until pursuit ends** retains reports until they change, are withdrawn or the pursuit ends. Turn it off to let reports expire on a timer. See [Police dispatch](police.md).

## Advanced

On [Advanced](assets/settings-en-advanced.png), switch immediately between DirectComposition (`dcomp`), Single swap chain (`single_swapchain`) and Layered window (`layered`), and choose between **GPU (Hardware)** (`hardware`, default, same-GPU DirectComposition for minimal FPS impact) and **CPU (WARP)** (`warp`, software fallback) rendering devices. You can also hide subtitles when the game loses focus and adjust pedestrian visibility checks, distance, fade start and speaker count. Reducing the maximum distance brings the fade start within that range.

**Diagnostic logging** adds details about dispatch, nearby speech, car radio and performance to `LeonidaSub.probe.log`. To check reception, press **Pause** and look for `reason` in [`[M3_RX]`](police.md#reading-m3_rx).

With **Require Alt** enabled, hold Alt to use shortcuts, including the settings key. Navigation and adjustment keys inside the panel stay the same. If shortcuts conflict, rebind them on the Shortcuts page first.

## Controls

With the panel closed, **PgUp** toggles visibility, **End** toggles the preview and **Pause** writes diagnostics.

On **Controls**, select an action and press **Enter** or **Space**. Hold Ctrl, Shift or Alt first if needed, then press the key. Press **Esc** to cancel (or **○** on controller), or **Backspace** / **Delete** to clear the binding. Keep a key assigned to **Open Settings**. If **Key unavailable** appears, choose another key. The panel checks duplicate and reserved keys. Other mods may have custom bindings.

Select **Reset Defaults** and press **Enter** / **Space** twice (or press **R** twice anywhere in the menu) to reset all panel options and shortcuts. Settings available only in the file are preserved.

## Editing the file

Use `LeonidaSub.toml` beside the ASI to set the database directory, font files and families, HDR paper white and overlay frame rate, and to fine-tune spacing, position and timing.

Under `[police]`, `caption_trigger` takes precedence over the old `show_ambient_captions` setting. With only the old setting present, `true` maps to `always` and `false` to `wanted_only`. With neither setting present, the default is `auto`.

See the [configuration example](../LeonidaSub.example.toml). If a previous binding already uses `\`, set `panel_vk` to a free Windows key code under `[hotkeys]`. Old config files containing removed keys (`ui_language`, `language`, `language_vk`, `cycle_bilingual_vk`) are still accepted and ignored.

The plugin checks the file about once a second. It keeps comments and unrelated settings when saving. If the file is invalid or changes during a save, check `LeonidaSub.probe.log` and correct the file before trying again. Reload the plugin after changing font families or files. To reopen a replaced subtitle database, assign **Reload files** or reload the plugin.
