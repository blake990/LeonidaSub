use crate::config::{HistorySide, NpcCaptionStyle, RenderBackend, RenderDeviceMode};
use crate::controls::{Action, Chord};
use crate::i18n::Message as M;
use crate::{
    ChannelDisplayMode as Mode, LeonidaConfig, NativeSubtitleSize as Size, OverlayAnchor,
    PoliceCaptionTrigger,
};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControllerButton {
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
    Cross,
    Square,
    Triangle,
    Circle,
    L1,
    R1,
    L3,
    ToggleHistoryCombo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowIcon {
    Subtitles,
    Radio,
    Lyrics,
    Pedestrian,
    Style,
    Backdrop,
    Occlusion,
    Police,
    Size,
    Sliders,
    Outline,
    Opacity,
    Display,
    Clock,
    Shield,
    Location,
    Key,
    Reset,
    Eye,
    Log,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Enabled,
    Radio,
    Music,
    Npc,
    NpcStyle,
    NpcBackdrop,
    NpcBlockedOpacity,
    HistoryEnabled,
    HistorySideSetting,
    HistorySaveToFile,
    Police,
    Font,
    FollowSize,
    Scale,
    NpcScale,
    Outline,
    Opacity,
    Lines,
    SongInfo,
    Caption,
    Trigger,
    Board,
    Banner,
    KeepIntel,
    Anchor,
    EventTime,
    IntelTime,
    Backend,
    Device,
    HideUnfocused,
    Sight,
    Distance,
    FadeDistance,
    Count,
    RequireAlt,
    Probe,
    Binding(Action),
    Reset,
}

use Item::*;

const TABS: [M; 5] = [M::Channels, M::Style, M::Dispatch, M::Advanced, M::Keys];
const PAGES: [&[Item]; TABS.len()] = [
    &[
        Enabled,
        Radio,
        Music,
        Police,
        Npc,
        NpcStyle,
        NpcBackdrop,
        NpcBlockedOpacity,
        HistoryEnabled,
        HistorySideSetting,
        HistorySaveToFile,
    ],
    &[
        Font, FollowSize, Scale, NpcScale, Outline, Opacity, Lines, SongInfo,
    ],
    &[
        Caption, Trigger, Board, Banner, KeepIntel, Anchor, EventTime, IntelTime,
    ],
    &[
        Backend,
        Device,
        HideUnfocused,
        Sight,
        Distance,
        FadeDistance,
        Count,
        RequireAlt,
        Probe,
    ],
    &[
        Binding(Action::Panel),
        Binding(Action::Toggle),
        Binding(Action::History),
        Binding(Action::Preview),
        Binding(Action::Reload),
        Binding(Action::Dump),
        Reset,
    ],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    None,
    Changed,
    Preview,
    Reload,
    Dump,
}

#[derive(Debug, Default)]
pub struct Settings {
    pub open: bool,
    page: usize,
    row: usize,
    capturing: bool,
    confirm_reset: bool,
    using_controller: bool,
    notice: Option<M>,
}

#[derive(Debug, Clone, Hash)]
pub struct Row {
    pub label: &'static str,
    pub value: String,
    pub switch: Option<bool>,
    pub slider: Option<u8>,
    pub enabled: bool,
    pub icon: RowIcon,
    pub is_selector: bool,
}

#[derive(Debug, Clone, Hash)]
pub struct PanelView {
    pub close_key: String,
    pub tabs: [&'static str; TABS.len()],
    pub page: usize,
    pub rows: Vec<Row>,
    pub selected: usize,
    pub capturing: bool,
    pub confirm_reset: bool,
    pub using_controller: bool,
    pub notice: Option<(&'static str, bool)>,
    pub description: &'static str,
    pub preview_style: (NpcCaptionStyle, u8, bool),
    pub hints: Vec<(&'static str, &'static str)>,
}

fn next<T: PartialEq>(values: &[T], current: &T, forward: bool) -> usize {
    let Some(index) = values.iter().position(|x| x == current) else {
        return 0;
    };
    (index + if forward { 1 } else { values.len() - 1 }) % values.len()
}

fn cycle<T: Copy + PartialEq>(current: &mut T, values: &[T], forward: bool) {
    *current = values[next(values, current, forward)];
}

fn reset(cfg: &mut LeonidaConfig) {
    let defaults = LeonidaConfig::default();
    cfg.general.enabled = defaults.general.enabled;
    cfg.general.hide_when_unfocused = defaults.general.hide_when_unfocused;
    cfg.general.probe_mode = defaults.general.probe_mode;
    cfg.music.display = defaults.music.display;
    cfg.music.show_header_card = defaults.music.show_header_card;
    cfg.radio.display = defaults.radio.display;
    cfg.npc.display = defaults.npc.display;
    cfg.police.display = defaults.police.display;
    cfg.police.show_caption = defaults.police.show_caption;
    cfg.police.caption_trigger = defaults.police.caption_trigger;
    cfg.police.show_status_card = defaults.police.show_status_card;
    cfg.police.show_major_event_banner = defaults.police.show_major_event_banner;
    cfg.police.keep_intel_until_clear = defaults.police.keep_intel_until_clear;
    cfg.police.anchor = defaults.police.anchor;
    cfg.police.major_event_duration_sec = defaults.police.major_event_duration_sec;
    cfg.police.fact_expire_sec = defaults.police.fact_expire_sec;
    cfg.npc.native_subtitle_size = defaults.npc.native_subtitle_size;
    cfg.npc.follow_native_subtitle_size = defaults.npc.follow_native_subtitle_size;
    cfg.npc.scale_multiplier = defaults.npc.scale_multiplier;
    cfg.npc.style = defaults.npc.style;
    cfg.npc.background_opacity = defaults.npc.background_opacity;
    cfg.npc.blocked_opacity = defaults.npc.blocked_opacity;
    cfg.npc.require_line_of_sight = defaults.npc.require_line_of_sight;
    cfg.npc.fade_start_distance_m = defaults.npc.fade_start_distance_m;
    cfg.render.backend = defaults.render.backend;
    cfg.render.device = defaults.render.device;
    cfg.render.ui_scale = defaults.render.ui_scale;
    cfg.render.outline = defaults.render.outline;
    cfg.render.opacity = defaults.render.opacity;
    cfg.npc.max_distance_m = defaults.npc.max_distance_m;
    cfg.npc.max_simultaneous = defaults.npc.max_simultaneous;
    cfg.music.max_visible_lines = defaults.music.max_visible_lines;
    cfg.history.enabled = defaults.history.enabled;
    cfg.history.side = defaults.history.side;
    cfg.history.save_to_file = defaults.history.save_to_file;
    cfg.hotkeys = defaults.hotkeys;
}

impl Settings {
    pub fn dismiss(&mut self) {
        *self = Self::default();
    }

    pub fn is_capturing(&self) -> bool {
        self.capturing
    }

    pub fn save_failed(&mut self) {
        self.notice = Some(M::SaveError);
    }

    fn item(&self) -> Item {
        PAGES[self.page][self.row]
    }

    fn clear_transient(&mut self) {
        self.notice = None;
        self.confirm_reset = false;
    }

    fn activate(&mut self, cfg: &mut LeonidaConfig, forward: bool, allow_capture: bool) -> Event {
        match self.item() {
            Binding(_) if allow_capture => {
                self.capturing = true;
                self.confirm_reset = false;
                Event::None
            }
            Binding(_) => Event::None,
            Reset if allow_capture => {
                if self.confirm_reset {
                    reset(cfg);
                    self.confirm_reset = false;
                    self.notice = Some(M::Loaded);
                    Event::Changed
                } else {
                    self.confirm_reset = true;
                    self.notice = Some(M::ConfirmReset);
                    Event::None
                }
            }
            Reset => Event::None,
            RequireAlt => {
                self.confirm_reset = false;
                let mut keys = cfg.hotkeys.clone();
                keys.require_alt = !keys.require_alt;
                if keys.validate().is_err() {
                    self.notice = Some(M::Conflict);
                    return Event::None;
                }
                cfg.hotkeys = keys;
                Event::Changed
            }
            item => {
                self.confirm_reset = false;
                item.adjust(cfg, forward);
                Event::Changed
            }
        }
    }

    /// Handle PlayStation controller input while the settings panel is open.
    pub fn controller_input(&mut self, btn: ControllerButton, cfg: &mut LeonidaConfig) -> Event {
        if !self.open {
            return Event::None;
        }
        self.using_controller = true;
        self.notice = None;
        let len = PAGES[self.page].len();

        if self.capturing {
            if btn == ControllerButton::Circle {
                self.capturing = false;
            }
            return Event::None;
        }

        match btn {
            ControllerButton::DpadUp => {
                self.confirm_reset = false;
                self.row = (self.row + len - 1) % len;
                Event::None
            }
            ControllerButton::DpadDown => {
                self.confirm_reset = false;
                self.row = (self.row + 1) % len;
                Event::None
            }
            ControllerButton::L1 => {
                self.confirm_reset = false;
                self.page = next(&TABS, &TABS[self.page], false);
                self.row = 0;
                Event::None
            }
            ControllerButton::R1 => {
                self.confirm_reset = false;
                self.page = next(&TABS, &TABS[self.page], true);
                self.row = 0;
                Event::None
            }
            ControllerButton::DpadRight => self.activate(cfg, true, false),
            ControllerButton::DpadLeft => self.activate(cfg, false, false),
            ControllerButton::Cross => self.activate(cfg, true, true),
            ControllerButton::Square => {
                if self.confirm_reset {
                    self.confirm_reset = false;
                    Event::None
                } else {
                    self.activate(cfg, false, false)
                }
            }
            ControllerButton::Circle => {
                if self.confirm_reset {
                    self.confirm_reset = false;
                } else {
                    self.dismiss();
                }
                Event::None
            }
            ControllerButton::Triangle
            | ControllerButton::L3
            | ControllerButton::ToggleHistoryCombo => Event::None,
        }
    }

    pub fn input(&mut self, key: Chord, cfg: &mut LeonidaConfig) -> Event {
        self.using_controller = false;
        self.notice = None;
        if self.capturing {
            // Escape cancels key rebinding.
            if key.vk == 0x1b && key.mods == 0 {
                self.capturing = false;
                return Event::None;
            }
            if let Binding(action) = self.item() {
                // Backspace or Delete clears non-panel bindings.
                let key = if matches!(key.vk, 0x08 | 0x2e) && key.mods == 0 {
                    Chord { vk: 0, mods: 0 }
                } else {
                    key
                };
                if cfg.hotkeys.bind(action, key) {
                    self.capturing = false;
                    return Event::Changed;
                }
                self.notice = Some(M::Conflict);
            }
            return Event::None;
        }
        if self.open {
            let len = PAGES[self.page].len();
            match (key.vk, key.mods) {
                // Escape: cancel reset prompt, or close menu.
                (0x1b, 0) => {
                    if self.confirm_reset {
                        self.confirm_reset = false;
                    } else {
                        self.dismiss();
                    }
                    return Event::None;
                }
                // Q / E: previous / next tab.
                (0x51, 0) => {
                    self.clear_transient();
                    self.page = next(&TABS, &TABS[self.page], false);
                    self.row = 0;
                    return Event::None;
                }
                (0x45, 0) => {
                    self.clear_transient();
                    self.page = next(&TABS, &TABS[self.page], true);
                    self.row = 0;
                    return Event::None;
                }
                // Up / Down arrows: select row.
                (0x26, 0) => {
                    self.clear_transient();
                    self.row = (self.row + len - 1) % len;
                    return Event::None;
                }
                (0x28, 0) => {
                    self.clear_transient();
                    self.row = (self.row + 1) % len;
                    return Event::None;
                }
                // Left / Right arrows: adjust value / cycle choice.
                (0x25, 0) => return self.activate(cfg, false, false),
                (0x27, 0) => return self.activate(cfg, true, false),
                // Enter / Space: toggle switch, cycle choice, start binding capture, or confirm reset.
                (0x0d | 0x20, 0) => return self.activate(cfg, true, true),
                // R: press twice to confirm resetting all defaults.
                (0x52, 0) => {
                    if self.confirm_reset {
                        reset(cfg);
                        self.confirm_reset = false;
                        self.notice = Some(M::Loaded);
                        return Event::Changed;
                    }
                    self.confirm_reset = true;
                    self.notice = Some(M::ConfirmReset);
                    return Event::None;
                }
                _ => return self.shortcut(key, cfg),
            }
        }
        self.shortcut(key, cfg)
    }

    fn shortcut(&mut self, key: Chord, cfg: &mut LeonidaConfig) -> Event {
        match cfg.hotkeys.action(key) {
            Some(Action::Panel) => {
                if self.open {
                    self.dismiss()
                } else {
                    self.open = true;
                }
                return Event::None;
            }
            Some(Action::Toggle) => cfg.general.enabled = !cfg.general.enabled,
            Some(Action::History) => return Event::None,
            Some(Action::Preview) => return Event::Preview,
            Some(Action::Reload) => return Event::Reload,
            Some(Action::Dump) => return Event::Dump,
            None => return Event::None,
        }
        Event::Changed
    }

    pub fn view(&self, cfg: &LeonidaConfig) -> PanelView {
        let mut rows = Vec::new();
        for &item in PAGES[self.page] {
            let mut row = item.row(cfg);
            if rows.len() == self.row && self.capturing {
                row.value = M::Capture.text().into();
            } else if item == Reset && self.confirm_reset {
                row.value = M::ConfirmReset.text().into();
            }
            rows.push(row);
        }
        let mut hints = Vec::new();
        if self.capturing {
            if self.using_controller {
                hints.push(("○", M::Cancel.text()));
            } else {
                if self.item() != Binding(Action::Panel) {
                    hints.push(("Del", M::Clear.text()));
                }
                hints.push(("Esc", M::Cancel.text()));
            }
        } else if self.using_controller {
            hints.push(("L1/R1", M::Page.text()));
            hints.push(("D-Pad", M::Move.text()));
            hints.push(("× / □", M::Change.text()));
            hints.push(("○", M::Close.text()));
        } else {
            hints.push(("Q / E", M::Page.text()));
            hints.push(("↑ ↓", M::Move.text()));
            hints.push(("← →", M::Change.text()));
            hints.push(("Enter / Space", M::ToggleHint.text()));
            hints.push(("R", M::Reset.text()));
            hints.push(("Esc", M::Close.text()));
        }
        let notice = self.notice.map(|id| {
            let is_warn = matches!(id, M::Conflict | M::SaveError | M::ConfirmReset);
            (id.text(), is_warn)
        });
        PanelView {
            close_key: cfg.hotkeys.chord(Action::Panel).label(),
            tabs: TABS.map(M::text),
            page: self.page,
            rows,
            selected: self.row,
            capturing: self.capturing,
            confirm_reset: self.confirm_reset,
            using_controller: self.using_controller,
            notice,
            description: self.item().description(),
            preview_style: (
                cfg.npc.style,
                (cfg.npc.background_opacity * 100.0)
                    .round()
                    .clamp(0.0, 100.0) as u8,
                cfg.render.outline,
            ),
            hints,
        }
    }
}

impl Item {
    fn is_enabled(self, cfg: &LeonidaConfig) -> bool {
        let master = cfg.general.enabled;
        let police_on = master && cfg.police.display == Mode::On;
        let npc_on = master && cfg.npc.display == Mode::On;
        let music_on = master && cfg.music.display == Mode::On;
        match self {
            Enabled | HistoryEnabled | Backend | Device | HideUnfocused | RequireAlt | Probe
            | Binding(_) | Reset => true,
            HistorySideSetting | HistorySaveToFile => cfg.history.enabled,
            Radio | Font | Scale | Outline | Opacity => master,
            Music | Lines | SongInfo => music_on,
            Npc | NpcStyle | NpcBackdrop | NpcBlockedOpacity | FollowSize | NpcScale | Sight
            | Distance | FadeDistance | Count => npc_on,
            Police => master,
            Caption | Trigger | Board | Banner | KeepIntel | Anchor | EventTime | IntelTime => {
                police_on
            }
        }
    }

    fn icon(self) -> RowIcon {
        match self {
            Enabled => RowIcon::Subtitles,
            Radio => RowIcon::Radio,
            Music | Lines | SongInfo => RowIcon::Lyrics,
            Npc | NpcScale | Count => RowIcon::Pedestrian,
            NpcStyle => RowIcon::Style,
            NpcBackdrop | Opacity => RowIcon::Backdrop,
            NpcBlockedOpacity => RowIcon::Occlusion,
            Police | Caption | Trigger | Board | Banner | KeepIntel => RowIcon::Police,
            Font | Scale | FollowSize => RowIcon::Size,
            Outline => RowIcon::Outline,
            Anchor => RowIcon::Location,
            EventTime | IntelTime => RowIcon::Clock,
            Backend | Device => RowIcon::Display,
            HideUnfocused => RowIcon::Eye,
            HistoryEnabled | HistorySideSetting => RowIcon::Subtitles,
            HistorySaveToFile => RowIcon::Log,
            Sight => RowIcon::Shield,
            Distance | FadeDistance => RowIcon::Sliders,
            RequireAlt | Binding(_) => RowIcon::Key,
            Probe => RowIcon::Log,
            Reset => RowIcon::Reset,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Enabled => "Turn all mod subtitles on or off in game.",
            Radio => "Show car radio hosts, news, and ads above native dialogue.",
            Music => "Scroll current song lyrics along the right edge.",
            Npc => "Show floating captions above nearby talking pedestrians.",
            NpcStyle => "Choose how captions appear above speakers.",
            NpcBackdrop => "Adjust how dark the backing behind pedestrian text is.",
            NpcBlockedOpacity => {
                "Brightness when your character blocks a speaker. 100% never fades."
            }
            HistoryEnabled => {
                "Keep a live session log of nearby street, radio, and police dialogue."
            }
            HistorySideSetting => {
                "Dock the Ambient Brief dialogue history panel on the right or left edge."
            }
            HistorySaveToFile => {
                "Append finalized dialogue lines to LeonidaSub.dialogue.txt next to the plugin."
            }
            Police => "Show police scanner captions and optional pursuit details.",
            Font => "Match the game's Small, Medium, or Large subtitle size.",
            FollowSize => "Apply the subtitle size preset to pedestrian captions too.",
            Scale => "Resize all mod menus, cards, and subtitles together.",
            NpcScale => "Extra size adjustment for pedestrian captions only.",
            Outline => "Draw a thin dark border around letters for bright skies.",
            Opacity => "Overall transparency for all subtitle elements.",
            Lines => "How many lyric lines stay visible at the same time.",
            SongInfo => "Show station, title, and artist above scrolling lyrics.",
            Caption => "Show spoken police dispatch lines at the bottom.",
            Trigger => "Choose when police scanner captions are allowed to show.",
            Board => "Show suspect, vehicle, and location details during a chase.",
            Banner => "Flash a brief banner for major pursuit events.",
            KeepIntel => "Keep collected chase details until your wanted level clears.",
            Anchor => "Pick where the police tactical board sits on screen.",
            EventTime => "How long each major event banner stays visible.",
            IntelTime => "How long an un-updated chase detail stays on the board.",
            Backend => "Choose the overlay drawing method.",
            Device => "Hardware GPU is fastest. Switch to CPU if you see driver issues.",
            HideUnfocused => "Hide the overlay whenever you Alt-Tab out of the game.",
            Sight => "Only show captions for pedestrians your character can see.",
            Distance => "Maximum distance to show pedestrian captions.",
            FadeDistance => "Distance where pedestrian captions begin to fade out.",
            Count => "Maximum number of talking pedestrians shown at once.",
            RequireAlt => "Require holding Alt with every keyboard shortcut.",
            Probe => "Write extra matching and timing info to the probe log.",
            Binding(Action::Panel) => "Shortcut that opens or closes this menu.",
            Binding(Action::Toggle) => "Shortcut that hides or shows all subtitles.",
            Binding(Action::History) => "Shortcut that opens or closes the dialogue history panel.",
            Binding(Action::Preview) => "Toggle sample captions to test your layout.",
            Binding(Action::Reload) => "Reload config and subtitle files without restarting.",
            Binding(Action::Dump) => "Save a diagnostics snapshot to LeonidaSub.probe.log.",
            Reset => "Reset every setting and shortcut back to default values.",
        }
    }

    fn adjust(self, cfg: &mut LeonidaConfig, forward: bool) {
        let step = if forward { 1.0 } else { -1.0 };
        let scale = |value: f32| ((value * 10.).round() + step).clamp(5., 25.) / 10.;
        let increment = |n: usize, limit| n.saturating_add_signed(step as isize).clamp(1, limit);
        let toggle_mode = |current: &mut Mode| {
            *current = match *current {
                Mode::Off => Mode::On,
                Mode::On => Mode::Off,
            };
        };
        match self {
            Enabled => cfg.general.enabled = !cfg.general.enabled,
            Music => toggle_mode(&mut cfg.music.display),
            Radio => toggle_mode(&mut cfg.radio.display),
            Npc => toggle_mode(&mut cfg.npc.display),
            Police => toggle_mode(&mut cfg.police.display),
            Font => cycle(
                &mut cfg.npc.native_subtitle_size,
                &[Size::Small, Size::Medium, Size::Large],
                forward,
            ),
            FollowSize => {
                cfg.npc.follow_native_subtitle_size = !cfg.npc.follow_native_subtitle_size
            }
            Scale => cfg.render.ui_scale = scale(cfg.render.ui_scale),
            NpcScale => cfg.npc.scale_multiplier = scale(cfg.npc.scale_multiplier),
            NpcStyle => cycle(&mut cfg.npc.style, NpcCaptionStyle::ALL, forward),
            NpcBackdrop => {
                let stepped = (cfg.npc.background_opacity * 20.0).round() + step;
                cfg.npc.background_opacity = stepped.clamp(0.0, 20.0) / 20.0;
            }
            NpcBlockedOpacity => {
                let stepped = (cfg.npc.blocked_opacity * 20.0).round() + step;
                cfg.npc.blocked_opacity = stepped.clamp(0.0, 20.0) / 20.0;
            }
            HistoryEnabled => cfg.history.enabled = !cfg.history.enabled,
            HistorySideSetting => {
                cycle(
                    &mut cfg.history.side,
                    &[HistorySide::Right, HistorySide::Left],
                    forward,
                );
            }
            HistorySaveToFile => cfg.history.save_to_file = !cfg.history.save_to_file,
            Outline => cfg.render.outline = !cfg.render.outline,
            Opacity => {
                cfg.render.opacity =
                    ((cfg.render.opacity * 10.0).round() + step).clamp(0.0, 10.0) / 10.0
            }
            SongInfo => cfg.music.show_header_card = !cfg.music.show_header_card,
            Caption => cfg.police.show_caption = !cfg.police.show_caption,
            Trigger => {
                use PoliceCaptionTrigger::*;
                cycle(
                    &mut cfg.police.caption_trigger,
                    &[Auto, WantedOnly, Always],
                    forward,
                );
            }
            Board => cfg.police.show_status_card = !cfg.police.show_status_card,
            Banner => cfg.police.show_major_event_banner = !cfg.police.show_major_event_banner,
            KeepIntel => cfg.police.keep_intel_until_clear = !cfg.police.keep_intel_until_clear,
            Anchor => {
                use OverlayAnchor::*;
                cycle(
                    &mut cfg.police.anchor,
                    &[
                        TopLeft,
                        TopRight,
                        BottomLeft,
                        BottomRight,
                        AboveMinimap,
                        BelowWanted,
                    ],
                    forward,
                );
            }
            EventTime => {
                cfg.police.major_event_duration_sec =
                    (cfg.police.major_event_duration_sec + step * 0.5).max(0.)
            }
            IntelTime => cfg.police.fact_expire_sec = (cfg.police.fact_expire_sec + step).max(0.),
            Backend => {
                use RenderBackend::*;
                cycle(
                    &mut cfg.render.backend,
                    &[Dcomp, SingleSwapchain, Layered],
                    forward,
                );
            }
            Device => {
                use RenderDeviceMode::*;
                cycle(&mut cfg.render.device, &[Warp, Hardware], forward);
            }
            HideUnfocused => cfg.general.hide_when_unfocused = !cfg.general.hide_when_unfocused,
            Sight => cfg.npc.require_line_of_sight = !cfg.npc.require_line_of_sight,
            Distance | FadeDistance => {
                if self == Distance {
                    cfg.npc.max_distance_m = (cfg.npc.max_distance_m + step).max(0.);
                } else {
                    cfg.npc.fade_start_distance_m += step;
                }
                cfg.npc.fade_start_distance_m = cfg
                    .npc
                    .fade_start_distance_m
                    .clamp(0., cfg.npc.max_distance_m);
            }
            Probe => cfg.general.probe_mode = !cfg.general.probe_mode,
            Count => cfg.npc.max_simultaneous = increment(cfg.npc.max_simultaneous, 4),
            Lines => cfg.music.max_visible_lines = increment(cfg.music.max_visible_lines, 9),
            Binding(_) | Reset | RequireAlt => (),
        }
    }

    fn row(self, cfg: &LeonidaConfig) -> Row {
        let mut switch = None;
        let mut slider = None;
        let mut is_selector = false;
        let mut toggle = |on| {
            switch = Some(on);
            (if on { M::On } else { M::Off }).text().to_owned()
        };
        let (label, value) = match self {
            Enabled => (M::Toggle, toggle(cfg.general.enabled)),
            Music => (M::Music, toggle(cfg.music.display == Mode::On)),
            Radio => (M::Radio, toggle(cfg.radio.display == Mode::On)),
            Npc => (M::Npc, toggle(cfg.npc.display == Mode::On)),
            Police => (M::Police, toggle(cfg.police.display == Mode::On)),
            Font => {
                is_selector = true;
                (
                    M::Font,
                    match cfg.npc.native_subtitle_size {
                        Size::Small => M::Small.text().into(),
                        Size::Medium => M::Medium.text().into(),
                        Size::Large => M::Large.text().into(),
                        Size::Custom(n) => format!("{n}%"),
                    },
                )
            }
            Scale => {
                slider =
                    Some((((cfg.render.ui_scale - 0.5) / 2.0) * 100.0).clamp(0.0, 100.0) as u8);
                (M::Scale, format!("{:.0}%", cfg.render.ui_scale * 100.0))
            }
            FollowSize => (M::FollowSize, toggle(cfg.npc.follow_native_subtitle_size)),
            NpcScale => {
                slider = Some(
                    (((cfg.npc.scale_multiplier - 0.5) / 2.0) * 100.0).clamp(0.0, 100.0) as u8,
                );
                (
                    M::NpcScale,
                    format!("{:.0}%", cfg.npc.scale_multiplier * 100.),
                )
            }
            NpcStyle => {
                is_selector = true;
                (
                    M::NpcStyle,
                    match cfg.npc.style {
                        NpcCaptionStyle::OffsetCallout => M::NpcStyleOffset,
                        NpcCaptionStyle::Mist => M::NpcStyleMist,
                        NpcCaptionStyle::Pill => M::NpcStylePill,
                        NpcCaptionStyle::LightBubble => M::NpcStyleLight,
                        NpcCaptionStyle::AccentTag => M::NpcStyleAccent,
                        NpcCaptionStyle::BottomStrip => M::NpcStyleStrip,
                        NpcCaptionStyle::NativeBar => M::NpcStyleNative,
                        NpcCaptionStyle::WarmSand => M::NpcStyleSand,
                    }
                    .text()
                    .into(),
                )
            }
            NpcBackdrop => {
                slider = Some(
                    (cfg.npc.background_opacity * 100.0)
                        .round()
                        .clamp(0.0, 100.0) as u8,
                );
                (
                    M::NpcBackdrop,
                    format!("{:.0}%", cfg.npc.background_opacity * 100.0),
                )
            }
            NpcBlockedOpacity => {
                slider = Some((cfg.npc.blocked_opacity * 100.0).round().clamp(0.0, 100.0) as u8);
                (
                    M::NpcBlockedOpacity,
                    format!("{:.0}%", cfg.npc.blocked_opacity * 100.0),
                )
            }
            HistoryEnabled => (M::History, toggle(cfg.history.enabled)),
            HistorySideSetting => {
                is_selector = true;
                (
                    M::HistorySide,
                    match cfg.history.side {
                        HistorySide::Right => M::SideRight,
                        HistorySide::Left => M::SideLeft,
                    }
                    .text()
                    .into(),
                )
            }
            HistorySaveToFile => (M::HistorySave, toggle(cfg.history.save_to_file)),
            Outline => (M::Outline, toggle(cfg.render.outline)),
            Opacity => {
                slider = Some((cfg.render.opacity * 100.0).round().clamp(0.0, 100.0) as u8);
                (M::Opacity, format!("{:.0}%", cfg.render.opacity * 100.0))
            }
            Distance => (M::Distance, format!("{} m", cfg.npc.max_distance_m)),
            FadeDistance => (
                M::FadeDistance,
                format!("{} m", cfg.npc.fade_start_distance_m),
            ),
            Count => {
                is_selector = true;
                (M::Count, cfg.npc.max_simultaneous.to_string())
            }
            Lines => {
                is_selector = true;
                (M::Lines, cfg.music.max_visible_lines.to_string())
            }
            SongInfo => (M::SongInfo, toggle(cfg.music.show_header_card)),
            Caption => (M::Caption, toggle(cfg.police.show_caption)),
            Trigger => {
                is_selector = true;
                (
                    M::Trigger,
                    match cfg.police.caption_trigger {
                        PoliceCaptionTrigger::Auto => M::Automatic,
                        PoliceCaptionTrigger::WantedOnly => M::WantedOnly,
                        PoliceCaptionTrigger::Always => M::Always,
                    }
                    .text()
                    .into(),
                )
            }
            Board => (M::Board, toggle(cfg.police.show_status_card)),
            Banner => (M::Banner, toggle(cfg.police.show_major_event_banner)),
            KeepIntel => (M::KeepIntel, toggle(cfg.police.keep_intel_until_clear)),
            Anchor => {
                is_selector = true;
                (
                    M::Anchor,
                    match cfg.police.anchor {
                        OverlayAnchor::TopLeft => M::TopLeft,
                        OverlayAnchor::TopRight => M::TopRight,
                        OverlayAnchor::BottomLeft => M::BottomLeft,
                        OverlayAnchor::BottomRight => M::BottomRight,
                        OverlayAnchor::AboveMinimap => M::AboveMinimap,
                        OverlayAnchor::BelowWanted => M::BelowWanted,
                    }
                    .text()
                    .into(),
                )
            }
            EventTime => (
                M::EventTime,
                format!("{} s", cfg.police.major_event_duration_sec),
            ),
            IntelTime => (M::IntelTime, format!("{} s", cfg.police.fact_expire_sec)),
            Backend => {
                is_selector = true;
                (
                    M::Backend,
                    match cfg.render.backend {
                        RenderBackend::Dcomp => M::Dcomp,
                        RenderBackend::SingleSwapchain => M::SingleSwapchain,
                        RenderBackend::Layered => M::Layered,
                    }
                    .text()
                    .into(),
                )
            }
            Device => {
                is_selector = true;
                (
                    M::Device,
                    match cfg.render.device {
                        RenderDeviceMode::Warp => M::Warp,
                        RenderDeviceMode::Hardware => M::Hardware,
                    }
                    .text()
                    .into(),
                )
            }
            HideUnfocused => (M::HideUnfocused, toggle(cfg.general.hide_when_unfocused)),
            Sight => (M::Sight, toggle(cfg.npc.require_line_of_sight)),
            RequireAlt => (M::RequireAlt, toggle(cfg.hotkeys.require_alt)),
            Probe => (M::Probe, toggle(cfg.general.probe_mode)),
            Binding(action) => (
                match action {
                    Action::Panel => M::Panel,
                    Action::Toggle => M::Toggle,
                    Action::History => M::History,
                    Action::Preview => M::Preview,
                    Action::Reload => M::Reload,
                    Action::Dump => M::Dump,
                },
                cfg.hotkeys.chord(action).label(),
            ),
            Reset => (M::Reset, "↺".into()),
        };
        Row {
            label: label.text(),
            value,
            switch,
            slider,
            enabled: self.is_enabled(cfg),
            icon: self.icon(),
            is_selector,
        }
    }
}
