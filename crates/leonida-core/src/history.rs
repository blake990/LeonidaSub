use crate::config::{HistorySide, LeonidaConfig};
use crate::controls::{Action, Chord};
use crate::panel::ControllerButton;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

const PHONE_WINDOW: Duration = Duration::from_secs(15);
const STREET_IDLE_WINDOW: Duration = Duration::from_secs(14);
const TOPIC_MAX_DIST_M: f32 = 8.0;
const PROXIMITY_MAX_DIST_M: f32 = 5.5;
const RADIO_WINDOW: Duration = Duration::from_secs(25);
const POLICE_WINDOW: Duration = Duration::from_secs(20);
const CPED_REUSE_JUMP_M: f32 = 15.0;
const CPED_REUSE_SILENCE: Duration = Duration::from_secs(45);
const HANDLE_CHURN_DEDUP_WINDOW: Duration = Duration::from_secs(3);
const LIVE_BADGE_WINDOW: Duration = Duration::from_secs(12);
const TOAST_DURATION: Duration = Duration::from_millis(1800);
const NORMAL_WINDOW_ENTRIES: usize = 24;
const ENLARGED_WINDOW_ENTRIES: usize = 34;
const PAGE_SCROLL_STEP: usize = 6;
const AGE_BUCKET_SEC: u64 = 5;

const PED_PALETTE: [u32; 6] = [
    0xF4C860, // Gold
    0xE879D0, // Orchid Pink
    0x68C3F8, // Vice Sky
    0x65D8B5, // Mint Aqua
    0xFF8368, // Coral
    0xB698FF, // Lavender
];
const OFFICER_COLOR: u32 = 0x74B9FF;
const RADIO_COLOR: u32 = 0xF7B955;
const CALLER_COLOR: u32 = 0xFF8368;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicRole {
    Initiator,
    Responder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TopicRef {
    pub topic_id: u16,
    pub slot: u8,
    pub role: TopicRole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryChannel {
    Street,
    Radio,
    Police,
}

impl HistoryChannel {
    pub fn log_label(self) -> &'static str {
        match self {
            Self::Street => "Street",
            Self::Radio => "Radio",
            Self::Police => "Police",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryTab {
    #[default]
    All,
    Street,
    Radio,
    Police,
}

impl HistoryTab {
    pub const ALL: [Self; 4] = [Self::All, Self::Street, Self::Radio, Self::Police];

    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Street,
            Self::Street => Self::Radio,
            Self::Radio => Self::Police,
            Self::Police => Self::All,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::All => Self::Police,
            Self::Street => Self::All,
            Self::Radio => Self::Street,
            Self::Police => Self::Radio,
        }
    }

    pub fn matches(self, channel: HistoryChannel) -> bool {
        match self {
            Self::All => true,
            Self::Street => channel == HistoryChannel::Street,
            Self::Radio => channel == HistoryChannel::Radio,
            Self::Police => channel == HistoryChannel::Police,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Street => "STREET",
            Self::Radio => "RADIO",
            Self::Police => "POLICE",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryAction {
    None,
    Changed,
    Closed,
    CopyText(String),
}

#[derive(Debug, Clone)]
pub struct SpeechObservation {
    pub channel: HistoryChannel,
    pub cped: usize,
    pub audio_id: u32,
    pub voice_hash: u32,
    pub track_id: String,
    pub instance_handle: u64,
    pub cue_idx: usize,
    pub text: String,
    pub world_pos: Option<[f32; 3]>,
    pub original_name: String,
    pub role_hint: Option<&'static str>,
    pub topics: Vec<TopicRef>,
    pub station_name: Option<String>,
    pub program_name: Option<String>,
    pub is_officer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HistoryUtteranceView {
    pub id: u64,
    pub speaker_label: String,
    pub speaker_color_hex: u32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HistoryGroupView {
    pub group_id: u64,
    pub channel: HistoryChannel,
    pub header_left: String,
    pub header_right: String,
    pub is_live: bool,
    pub utterances: Vec<HistoryUtteranceView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HistoryPanelView {
    pub side: HistorySide,
    pub enlarged: bool,
    pub clean_mode: bool,
    pub active_tab: HistoryTab,
    pub auto_follow: bool,
    pub unseen_while_scrolled: usize,
    pub using_controller: bool,
    pub close_key: String,
    pub toast: Option<String>,
    pub groups: Vec<HistoryGroupView>,
    pub total_filtered_entries: usize,
    pub visible_start_entry: usize,
    pub visible_end_entry: usize,
    pub can_scroll: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedLogLine {
    pub channel_label: String,
    pub speaker_label: String,
    pub text: String,
}

#[derive(Debug, Clone)]
struct SpeakerRecord {
    speaker_id: u32,
    cped: usize,
    audio_id: u32,
    voice_hash: u32,
    label: String,
    color_hex: u32,
    last_pos: Option<[f32; 3]>,
    last_seen_at: Instant,
}

#[derive(Debug, Clone)]
struct ConversationGroup {
    id: u64,
    channel: HistoryChannel,
    is_phone: bool,
    header_left: String,
    station_name: Option<String>,
    program_name: Option<String>,
    topic_ids: Vec<u16>,
    centroid: Option<[f32; 3]>,
    pos_count: u32,
    last_seen_at: Instant,
    sealed: bool,
    speakers: Vec<SpeakerRecord>,
    next_speaker_id: u32,
    next_stranger_num: u32,
    role_counts: HashMap<String, u32>,
    palette_idx: usize,
    phone_owner_cped: Option<usize>,
}

impl ConversationGroup {
    fn update_centroid(&mut self, pos: Option<[f32; 3]>) {
        let Some(p) = pos else {
            return;
        };
        if !p.iter().all(|v| v.is_finite()) {
            return;
        }
        match self.centroid {
            None => {
                self.centroid = Some(p);
                self.pos_count = 1;
            }
            Some(c) => {
                let n = self.pos_count as f32;
                let next_n = n + 1.0;
                self.centroid = Some([
                    (c[0] * n + p[0]) / next_n,
                    (c[1] * n + p[1]) / next_n,
                    (c[2] * n + p[2]) / next_n,
                ]);
                self.pos_count = self.pos_count.saturating_add(1);
            }
        }
    }

    fn assign_speaker(&mut self, obs: &SpeechObservation, now: Instant) -> (u32, String, u32) {
        if let Some(existing) = self.speakers.iter_mut().find(|sp| {
            if sp.cped != obs.cped || sp.audio_id != obs.audio_id {
                return false;
            }
            if sp.voice_hash != 0 && obs.voice_hash != 0 && sp.voice_hash != obs.voice_hash {
                return false;
            }
            if now.saturating_duration_since(sp.last_seen_at) > CPED_REUSE_SILENCE {
                return false;
            }
            if let (Some(prev), Some(curr)) = (sp.last_pos, obs.world_pos) {
                if dist_m(prev, curr) > CPED_REUSE_JUMP_M {
                    return false;
                }
            }
            true
        }) {
            if existing.voice_hash == 0 && obs.voice_hash != 0 {
                existing.voice_hash = obs.voice_hash;
            }
            if let Some(p) = obs.world_pos {
                if p.iter().all(|v| v.is_finite()) {
                    existing.last_pos = Some(p);
                }
            }
            existing.last_seen_at = now;
            return (
                existing.speaker_id,
                existing.label.clone(),
                existing.color_hex,
            );
        }

        let speaker_id = self.next_speaker_id;
        self.next_speaker_id += 1;

        let base_role: Option<String> = match obs.channel {
            HistoryChannel::Radio => obs
                .station_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    obs.program_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                })
                .or_else(|| obs.role_hint.map(str::to_owned))
                .or_else(|| Some("Radio".to_owned())),
            HistoryChannel::Police => Some(obs.role_hint.unwrap_or("Dispatch").to_owned()),
            HistoryChannel::Street => {
                if self.is_phone {
                    Some("Caller".to_owned())
                } else if obs.is_officer {
                    Some("Officer".to_owned())
                } else {
                    obs.role_hint.map(str::to_owned)
                }
            }
        };

        let (label, color_hex) = if let Some(role) = base_role {
            let count = self.role_counts.entry(role.clone()).or_insert(0);
            *count += 1;
            let numbered = if *count == 1 {
                role
            } else {
                format!("{role} {}", *count)
            };
            let color = match obs.channel {
                HistoryChannel::Radio => RADIO_COLOR,
                HistoryChannel::Police => OFFICER_COLOR,
                HistoryChannel::Street if self.is_phone => CALLER_COLOR,
                HistoryChannel::Street if obs.is_officer => OFFICER_COLOR,
                HistoryChannel::Street => {
                    let c = PED_PALETTE[self.palette_idx % PED_PALETTE.len()];
                    self.palette_idx += 1;
                    c
                }
            };
            (numbered, color)
        } else {
            let num = self.next_stranger_num;
            self.next_stranger_num += 1;
            let color = PED_PALETTE[self.palette_idx % PED_PALETTE.len()];
            self.palette_idx += 1;
            (format!("Stranger {num}"), color)
        };

        self.speakers.push(SpeakerRecord {
            speaker_id,
            cped: obs.cped,
            audio_id: obs.audio_id,
            voice_hash: obs.voice_hash,
            label: label.clone(),
            color_hex,
            last_pos: obs.world_pos.filter(|p| p.iter().all(|v| v.is_finite())),
            last_seen_at: now,
        });
        (speaker_id, label, color_hex)
    }
}

#[derive(Debug, Clone)]
struct Utterance {
    id: u64,
    group_id: u64,
    channel: HistoryChannel,
    cped: usize,
    track_id: String,
    instance_handle: u64,
    last_cue_idx: usize,
    speaker_label: String,
    speaker_color_hex: u32,
    text: String,
    updated_at: Instant,
    logged: bool,
}

#[derive(Debug)]
pub struct DialogueHistory {
    pub open: bool,
    pub enlarged: bool,
    pub clean_mode: bool,
    pub active_tab: HistoryTab,
    pub auto_follow: bool,
    pub scroll_offset_entries: usize,
    pub unseen_while_scrolled: usize,
    pub using_controller: bool,
    toast: Option<(String, Instant)>,
    utterances: VecDeque<Utterance>,
    groups: Vec<ConversationGroup>,
    next_utterance_id: u64,
    next_group_id: u64,
    last_age_bucket: u64,
    origin: Instant,
}

impl Default for DialogueHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl DialogueHistory {
    pub fn new() -> Self {
        Self {
            open: false,
            enlarged: false,
            clean_mode: false,
            active_tab: HistoryTab::All,
            auto_follow: true,
            scroll_offset_entries: 0,
            unseen_while_scrolled: 0,
            using_controller: false,
            toast: None,
            utterances: VecDeque::new(),
            groups: Vec::new(),
            next_utterance_id: 1,
            next_group_id: 1,
            last_age_bucket: 0,
            origin: Instant::now(),
        }
    }

    pub fn open_panel(&mut self, using_controller: bool) {
        self.open = true;
        self.using_controller = using_controller;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.toast = None;
    }

    pub fn toggle(&mut self, using_controller: bool) {
        if self.open {
            self.close();
        } else {
            self.open_panel(using_controller);
        }
    }

    pub fn on_scene_break(&mut self) {
        for g in &mut self.groups {
            g.sealed = true;
        }
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        let mut dirty = false;
        if let Some((_, expires_at)) = &self.toast {
            if now >= *expires_at {
                self.toast = None;
                dirty = true;
            }
        }
        let bucket = now.saturating_duration_since(self.origin).as_secs() / AGE_BUCKET_SEC;
        if self.open && bucket != self.last_age_bucket {
            self.last_age_bucket = bucket;
            dirty = true;
        }
        dirty
    }

    pub fn record(&mut self, obs: SpeechObservation, cfg: &LeonidaConfig, now: Instant) -> bool {
        let text = obs.text.trim();
        if text.is_empty() {
            return false;
        }

        // 1. Multi-cue live merge & Keys churn dedup.
        if let Some(pos) = self.utterances.iter().rposition(|u| {
            u.channel == obs.channel
                && u.cped == obs.cped
                && u.track_id == obs.track_id
                && u.instance_handle == obs.instance_handle
        }) {
            let u = &mut self.utterances[pos];
            if obs.cue_idx <= u.last_cue_idx {
                return false;
            }
            if !u.text.ends_with(' ') {
                u.text.push(' ');
            }
            u.text.push_str(text);
            u.last_cue_idx = obs.cue_idx;
            u.updated_at = now;
            u.logged = false;
            let gid = u.group_id;
            if let Some(g) = self.groups.iter_mut().find(|g| g.id == gid) {
                g.last_seen_at = now;
                g.update_centroid(obs.world_pos);
            }
            return true;
        }

        // Guard against identical line churn across transient handle changes.
        if self.utterances.iter().rev().take(16).any(|u| {
            u.channel == obs.channel
                && u.cped == obs.cped
                && u.track_id == obs.track_id
                && u.last_cue_idx == obs.cue_idx
                && u.text.ends_with(text)
                && now.saturating_duration_since(u.updated_at) <= HANDLE_CHURN_DEDUP_WINDOW
        }) {
            return false;
        }

        // 2. Match or create conversation group.
        let is_phone = obs.channel == HistoryChannel::Street
            && obs.original_name.len() >= 6
            && obs.original_name[..6].eq_ignore_ascii_case("phone_");

        let group_idx = self.find_matching_group(&obs, is_phone, now);
        let g_idx = match group_idx {
            Some(i) => i,
            None => {
                let id = self.next_group_id;
                self.next_group_id += 1;
                let header_left = match obs.channel {
                    HistoryChannel::Street if is_phone => "PHONE CALL".to_owned(),
                    HistoryChannel::Street => "STREET".to_owned(),
                    HistoryChannel::Radio => match obs
                        .station_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        Some(st) => format!("RADIO · {}", st.to_ascii_uppercase()),
                        None => "RADIO".to_owned(),
                    },
                    HistoryChannel::Police => "POLICE".to_owned(),
                };
                self.groups.push(ConversationGroup {
                    id,
                    channel: obs.channel,
                    is_phone,
                    header_left,
                    station_name: obs.station_name.clone(),
                    program_name: obs.program_name.clone(),
                    topic_ids: obs.topics.iter().map(|t| t.topic_id).collect(),
                    centroid: None,
                    pos_count: 0,
                    last_seen_at: now,
                    sealed: false,
                    speakers: Vec::new(),
                    next_speaker_id: 1,
                    next_stranger_num: 1,
                    role_counts: HashMap::new(),
                    palette_idx: 0,
                    phone_owner_cped: is_phone.then_some(obs.cped),
                });
                self.groups.len() - 1
            }
        };

        let group = &mut self.groups[g_idx];
        group.last_seen_at = now;
        group.update_centroid(obs.world_pos);
        for t in &obs.topics {
            if !group.topic_ids.contains(&t.topic_id) {
                group.topic_ids.push(t.topic_id);
            }
        }
        let (_, speaker_label, speaker_color_hex) = group.assign_speaker(&obs, now);
        let group_id = group.id;

        let id = self.next_utterance_id;
        self.next_utterance_id += 1;
        self.utterances.push_back(Utterance {
            id,
            group_id,
            channel: obs.channel,
            cped: obs.cped,
            track_id: obs.track_id,
            instance_handle: obs.instance_handle,
            last_cue_idx: obs.cue_idx,
            speaker_label,
            speaker_color_hex,
            text: text.to_owned(),
            updated_at: now,
            logged: false,
        });

        let cap = cfg.history.max_entries.clamp(20, 1000);
        while self.utterances.len() > cap {
            self.utterances.pop_front();
        }
        self.prune_orphan_groups();

        if !self.auto_follow && self.active_tab.matches(obs.channel) {
            self.unseen_while_scrolled = self.unseen_while_scrolled.saturating_add(1);
            self.scroll_offset_entries = self.scroll_offset_entries.saturating_add(1);
            let max_scroll = self.max_scroll_offset();
            self.scroll_offset_entries = self.scroll_offset_entries.min(max_scroll);
        }
        true
    }

    fn find_matching_group(
        &self,
        obs: &SpeechObservation,
        is_phone: bool,
        now: Instant,
    ) -> Option<usize> {
        match obs.channel {
            HistoryChannel::Street if is_phone => {
                self.groups.iter().enumerate().rev().find_map(|(i, g)| {
                    (!g.sealed
                        && g.channel == HistoryChannel::Street
                        && g.is_phone
                        && g.phone_owner_cped == Some(obs.cped)
                        && now.saturating_duration_since(g.last_seen_at) <= PHONE_WINDOW)
                        .then_some(i)
                })
            }
            HistoryChannel::Street => {
                // First pass: matching topic_id within 8.0m and 14s idle.
                if !obs.topics.is_empty() {
                    let mut best: Option<(f32, usize)> = None;
                    for (i, g) in self.groups.iter().enumerate() {
                        if g.sealed || g.channel != HistoryChannel::Street || g.is_phone {
                            continue;
                        }
                        if now.saturating_duration_since(g.last_seen_at) > STREET_IDLE_WINDOW {
                            continue;
                        }
                        let shares_topic = obs
                            .topics
                            .iter()
                            .any(|t| g.topic_ids.contains(&t.topic_id));
                        if !shares_topic {
                            continue;
                        }
                        let dist = match (g.centroid, obs.world_pos) {
                            (Some(c), Some(p)) => dist_m(c, p),
                            _ => 0.0,
                        };
                        if dist <= TOPIC_MAX_DIST_M
                            && best.is_none_or(|(best_d, _)| dist < best_d)
                        {
                            best = Some((dist, i));
                        }
                    }
                    if let Some((_, i)) = best {
                        return Some(i);
                    }
                }
                // Fallback: nearest open Street group within 5.5m and 14s idle.
                let mut best: Option<(f32, usize)> = None;
                for (i, g) in self.groups.iter().enumerate() {
                    if g.sealed || g.channel != HistoryChannel::Street || g.is_phone {
                        continue;
                    }
                    if now.saturating_duration_since(g.last_seen_at) > STREET_IDLE_WINDOW {
                        continue;
                    }
                    let dist = match (g.centroid, obs.world_pos) {
                        (Some(c), Some(p)) => dist_m(c, p),
                        _ => continue,
                    };
                    if dist <= PROXIMITY_MAX_DIST_M
                        && best.is_none_or(|(best_d, _)| dist < best_d)
                    {
                        best = Some((dist, i));
                    }
                }
                best.map(|(_, i)| i)
            }
            HistoryChannel::Radio => self.groups.iter().enumerate().rev().find_map(|(i, g)| {
                (!g.sealed
                    && g.channel == HistoryChannel::Radio
                    && g.station_name == obs.station_name
                    && g.program_name == obs.program_name
                    && now.saturating_duration_since(g.last_seen_at) <= RADIO_WINDOW)
                    .then_some(i)
            }),
            HistoryChannel::Police => self.groups.iter().enumerate().rev().find_map(|(i, g)| {
                (!g.sealed
                    && g.channel == HistoryChannel::Police
                    && now.saturating_duration_since(g.last_seen_at) <= POLICE_WINDOW)
                    .then_some(i)
            }),
        }
    }

    fn prune_orphan_groups(&mut self) {
        let mut active_ids = Vec::with_capacity(self.groups.len());
        for u in &self.utterances {
            if !active_ids.contains(&u.group_id) {
                active_ids.push(u.group_id);
            }
        }
        self.groups.retain(|g| active_ids.contains(&g.id));
    }

    /// Yield utterances whose idle window has elapsed so multi-cue merges finalize before logging.
    pub fn take_completed_logs(&mut self, now: Instant) -> Vec<CompletedLogLine> {
        let mut out = Vec::new();
        for u in &mut self.utterances {
            if u.logged {
                continue;
            }
            let settle = match u.channel {
                HistoryChannel::Street => Duration::from_secs(6),
                HistoryChannel::Radio | HistoryChannel::Police => Duration::from_secs(4),
            };
            if now.saturating_duration_since(u.updated_at) >= settle {
                u.logged = true;
                out.push(CompletedLogLine {
                    channel_label: u.channel.log_label().to_owned(),
                    speaker_label: u.speaker_label.clone(),
                    text: u.text.clone(),
                });
            }
        }
        out
    }

    /// Flush all unlogged utterances (used on clean shutdown).
    pub fn flush_all_logs(&mut self) -> Vec<CompletedLogLine> {
        let mut out = Vec::new();
        for u in &mut self.utterances {
            if !u.logged {
                u.logged = true;
                out.push(CompletedLogLine {
                    channel_label: u.channel.log_label().to_owned(),
                    speaker_label: u.speaker_label.clone(),
                    text: u.text.clone(),
                });
            }
        }
        out
    }

    /// Discard pending log flags when `save_to_file` is disabled so enabling it later starts fresh.
    pub fn mark_all_logged(&mut self) {
        for u in &mut self.utterances {
            u.logged = true;
        }
    }

    fn filtered_count(&self) -> usize {
        self.utterances
            .iter()
            .filter(|u| self.active_tab.matches(u.channel))
            .count()
    }

    fn window_cap(&self) -> usize {
        if self.enlarged {
            ENLARGED_WINDOW_ENTRIES
        } else {
            NORMAL_WINDOW_ENTRIES
        }
    }

    fn max_scroll_offset(&self) -> usize {
        self.filtered_count().saturating_sub(self.window_cap())
    }

    fn jump_to_live(&mut self) {
        self.auto_follow = true;
        self.scroll_offset_entries = 0;
        self.unseen_while_scrolled = 0;
    }

    fn scroll_up(&mut self, step: usize) {
        let max_scroll = self.max_scroll_offset();
        if max_scroll == 0 {
            return;
        }
        self.auto_follow = false;
        self.scroll_offset_entries = (self.scroll_offset_entries + step).min(max_scroll);
    }

    fn scroll_down(&mut self, step: usize) {
        let next = self.scroll_offset_entries.saturating_sub(step);
        self.scroll_offset_entries = next;
        if next == 0 {
            self.jump_to_live();
        }
    }

    fn format_active_conversation(&self) -> Option<String> {
        let filtered: Vec<&Utterance> = self
            .utterances
            .iter()
            .filter(|u| self.active_tab.matches(u.channel))
            .collect();
        if filtered.is_empty() {
            return None;
        }
        let end = filtered.len().saturating_sub(self.scroll_offset_entries);
        let active_gid = filtered.get(end.saturating_sub(1))?.group_id;
        let header = self
            .groups
            .iter()
            .find(|g| g.id == active_gid)
            .map(|g| g.header_left.as_str())
            .unwrap_or("AMBIENT");
        let mut out = format!("[{header}]\r\n");
        for u in filtered.iter().filter(|u| u.group_id == active_gid) {
            out.push_str(&format!("{}: {}\r\n", u.speaker_label, u.text));
        }
        Some(out.trim_end().to_owned())
    }

    fn trigger_copy(&mut self, now: Instant) -> HistoryAction {
        if let Some(text) = self.format_active_conversation() {
            self.toast = Some(("Copied".to_owned(), now + TOAST_DURATION));
            HistoryAction::CopyText(text)
        } else {
            self.toast = Some(("No dialogue".to_owned(), now + TOAST_DURATION));
            HistoryAction::Changed
        }
    }

    pub fn keyboard_input(
        &mut self,
        key: Chord,
        cfg: &LeonidaConfig,
        now: Instant,
    ) -> HistoryAction {
        self.using_controller = false;
        if !self.open {
            return HistoryAction::None;
        }
        if cfg.hotkeys.action(key) == Some(Action::History) || (key.vk == 0x1b && key.mods == 0) {
            self.close();
            return HistoryAction::Closed;
        }
        match (key.vk, key.mods) {
            // '/' toggles enlarged / normal size.
            (0xbf, 0) => {
                self.enlarged = !self.enlarged;
                let max_scroll = self.max_scroll_offset();
                self.scroll_offset_entries = self.scroll_offset_entries.min(max_scroll);
                if self.scroll_offset_entries == 0 {
                    self.jump_to_live();
                }
                HistoryAction::Changed
            }
            // Tab toggles Clean Screenshot Mode.
            (0x09, 0) => {
                self.clean_mode = !self.clean_mode;
                HistoryAction::Changed
            }
            // Q / Left: previous tab.
            (0x51 | 0x25, 0) => {
                self.active_tab = self.active_tab.prev();
                self.jump_to_live();
                HistoryAction::Changed
            }
            // E / Right: next tab.
            (0x45 | 0x27, 0) => {
                self.active_tab = self.active_tab.next();
                self.jump_to_live();
                HistoryAction::Changed
            }
            // Up / Down arrows: scroll.
            (0x26, 0) => {
                self.scroll_up(1);
                HistoryAction::Changed
            }
            (0x28, 0) => {
                self.scroll_down(1);
                HistoryAction::Changed
            }
            // PageUp / PageDown: fast scroll.
            (0x21, 0) => {
                self.scroll_up(PAGE_SCROLL_STEP);
                HistoryAction::Changed
            }
            (0x22, 0) => {
                self.scroll_down(PAGE_SCROLL_STEP);
                HistoryAction::Changed
            }
            // End: jump to live.
            (0x23, 0) => {
                self.jump_to_live();
                HistoryAction::Changed
            }
            // C: copy active conversation.
            (0x43, 0) => self.trigger_copy(now),
            _ => HistoryAction::None,
        }
    }

    pub fn controller_input(&mut self, btn: ControllerButton, now: Instant) -> HistoryAction {
        self.using_controller = true;
        if btn == ControllerButton::ToggleHistoryCombo {
            self.toggle(true);
            return if self.open {
                HistoryAction::Changed
            } else {
                HistoryAction::Closed
            };
        }
        if !self.open {
            return HistoryAction::None;
        }
        match btn {
            ControllerButton::Circle => {
                self.close();
                HistoryAction::Closed
            }
            ControllerButton::L3 => {
                self.enlarged = !self.enlarged;
                let max_scroll = self.max_scroll_offset();
                self.scroll_offset_entries = self.scroll_offset_entries.min(max_scroll);
                if self.scroll_offset_entries == 0 {
                    self.jump_to_live();
                }
                HistoryAction::Changed
            }
            ControllerButton::Square => {
                self.clean_mode = !self.clean_mode;
                HistoryAction::Changed
            }
            ControllerButton::L1 => {
                self.active_tab = self.active_tab.prev();
                self.jump_to_live();
                HistoryAction::Changed
            }
            ControllerButton::R1 => {
                self.active_tab = self.active_tab.next();
                self.jump_to_live();
                HistoryAction::Changed
            }
            ControllerButton::DpadUp => {
                self.scroll_up(1);
                HistoryAction::Changed
            }
            ControllerButton::DpadDown => {
                self.scroll_down(1);
                HistoryAction::Changed
            }
            ControllerButton::Cross => {
                self.jump_to_live();
                HistoryAction::Changed
            }
            ControllerButton::Triangle => self.trigger_copy(now),
            ControllerButton::DpadLeft | ControllerButton::DpadRight => HistoryAction::None,
            ControllerButton::ToggleHistoryCombo => unreachable!(),
        }
    }

    pub fn view(&self, cfg: &LeonidaConfig, now: Instant) -> HistoryPanelView {
        let filtered: Vec<&Utterance> = self
            .utterances
            .iter()
            .filter(|u| self.active_tab.matches(u.channel))
            .collect();
        let total = filtered.len();
        let cap = self.window_cap();
        let max_scroll = total.saturating_sub(cap);
        let offset = self.scroll_offset_entries.min(max_scroll);
        let end = total.saturating_sub(offset);
        let start = end.saturating_sub(cap);

        let mut groups: Vec<HistoryGroupView> = Vec::new();
        for u in &filtered[start..end] {
            let utt_view = HistoryUtteranceView {
                id: u.id,
                speaker_label: u.speaker_label.clone(),
                speaker_color_hex: u.speaker_color_hex,
                text: u.text.clone(),
            };
            if let Some(pos) = groups.iter().position(|g| g.group_id == u.group_id) {
                let mut existing = groups.remove(pos);
                existing.utterances.push(utt_view);
                groups.push(existing);
            } else {
                let meta = self.groups.iter().find(|g| g.id == u.group_id);
                let (header_left, last_seen, sealed) = match meta {
                    Some(g) => (g.header_left.clone(), g.last_seen_at, g.sealed),
                    None => (
                        u.channel.log_label().to_ascii_uppercase(),
                        u.updated_at,
                        true,
                    ),
                };
                let age = now.saturating_duration_since(last_seen);
                let is_live = !sealed && age <= LIVE_BADGE_WINDOW;
                let header_right = if is_live {
                    if self.clean_mode {
                        "Just now".to_owned()
                    } else {
                        "LIVE".to_owned()
                    }
                } else {
                    format_relative_age(age)
                };
                groups.push(HistoryGroupView {
                    group_id: u.group_id,
                    channel: u.channel,
                    header_left,
                    header_right,
                    is_live,
                    utterances: vec![utt_view],
                });
            }
        }

        let toast = self
            .toast
            .as_ref()
            .filter(|(_, exp)| now < *exp)
            .map(|(msg, _)| msg.clone());

        HistoryPanelView {
            side: cfg.history.side,
            enlarged: self.enlarged,
            clean_mode: self.clean_mode,
            active_tab: self.active_tab,
            auto_follow: self.auto_follow,
            unseen_while_scrolled: self.unseen_while_scrolled,
            using_controller: self.using_controller,
            close_key: cfg.hotkeys.chord(Action::History).label(),
            toast,
            groups,
            total_filtered_entries: total,
            visible_start_entry: start,
            visible_end_entry: end,
            can_scroll: total > cap,
        }
    }

    /// Realistic sample conversations matching `docs/assets/dialogue-history-concept-1.png`.
    pub fn sample_view(
        side: HistorySide,
        enlarged: bool,
        clean_mode: bool,
        using_controller: bool,
    ) -> HistoryPanelView {
        let mut groups = vec![
            HistoryGroupView {
                group_id: 1,
                channel: HistoryChannel::Street,
                header_left: "STREET".to_owned(),
                header_right: "1m ago".to_owned(),
                is_live: false,
                utterances: vec![
                    HistoryUtteranceView {
                        id: 1,
                        speaker_label: "Officer".to_owned(),
                        speaker_color_hex: OFFICER_COLOR,
                        text: "Keep it moving, folks. Don't block the crosswalk.".to_owned(),
                    },
                    HistoryUtteranceView {
                        id: 2,
                        speaker_label: "Stranger 1".to_owned(),
                        speaker_color_hex: PED_PALETTE[0],
                        text: "Relax, officer, we're just waiting on our ride.".to_owned(),
                    },
                ],
            },
            HistoryGroupView {
                group_id: 2,
                channel: HistoryChannel::Street,
                header_left: "PHONE CALL".to_owned(),
                header_right: "35s ago".to_owned(),
                is_live: false,
                utterances: vec![HistoryUtteranceView {
                    id: 3,
                    speaker_label: "Caller".to_owned(),
                    speaker_color_hex: CALLER_COLOR,
                    text: "No, I told you — put the coolers in the back, I'm ten minutes out."
                        .to_owned(),
                }],
            },
            HistoryGroupView {
                group_id: 3,
                channel: HistoryChannel::Street,
                header_left: "STREET".to_owned(),
                header_right: if clean_mode {
                    "Just now".to_owned()
                } else {
                    "LIVE".to_owned()
                },
                is_live: true,
                utterances: vec![
                    HistoryUtteranceView {
                        id: 4,
                        speaker_label: "Stranger 1".to_owned(),
                        speaker_color_hex: PED_PALETTE[0],
                        text: "I seen your cousin out on the block in La Pearl.".to_owned(),
                    },
                    HistoryUtteranceView {
                        id: 5,
                        speaker_label: "Stranger 2".to_owned(),
                        speaker_color_hex: PED_PALETTE[1],
                        text: "Wait, Marcus? Tell me he wasn't in that beat-up Sabre again."
                            .to_owned(),
                    },
                    HistoryUtteranceView {
                        id: 6,
                        speaker_label: "Stranger 1".to_owned(),
                        speaker_color_hex: PED_PALETTE[0],
                        text: "Worse. Bumper held on with duct tape and still blasting bass at nine in the morning."
                            .to_owned(),
                    },
                    HistoryUtteranceView {
                        id: 7,
                        speaker_label: "Stranger 3".to_owned(),
                        speaker_color_hex: PED_PALETTE[3],
                        text: "Man, that car's gonna outlive all of us. He's never selling that thing."
                            .to_owned(),
                    },
                ],
            },
        ];

        if enlarged {
            groups.insert(
                0,
                HistoryGroupView {
                    group_id: 0,
                    channel: HistoryChannel::Radio,
                    header_left: "RADIO · COAST FM".to_owned(),
                    header_right: "2m ago".to_owned(),
                    is_live: false,
                    utterances: vec![HistoryUtteranceView {
                        id: 0,
                        speaker_label: "Coast FM".to_owned(),
                        speaker_color_hex: RADIO_COLOR,
                        text: "Humidity is climbing fast down by Ocean Beach — keep the windows down and the AC cranked.".to_owned(),
                    }],
                },
            );
        }

        let visible_count: usize = groups.iter().map(|g| g.utterances.len()).sum();
        let total = visible_count + 12;
        HistoryPanelView {
            side,
            enlarged,
            clean_mode,
            active_tab: HistoryTab::All,
            auto_follow: true,
            unseen_while_scrolled: 0,
            using_controller,
            close_key: "`".to_owned(),
            toast: None,
            groups,
            total_filtered_entries: total,
            visible_start_entry: total - visible_count,
            visible_end_entry: total,
            can_scroll: true,
        }
    }
}

fn format_relative_age(age: Duration) -> String {
    let secs = age.as_secs();
    if secs < 60 {
        format!("{}s ago", secs.max(1))
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else {
        format!("{}h ago", secs / 3600)
    }
}

fn dist_m(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(cped: usize, track: &str, cue_idx: usize, text: &str) -> SpeechObservation {
        SpeechObservation {
            channel: HistoryChannel::Street,
            cped,
            audio_id: 100 + cped as u32,
            voice_hash: 0xAA00 + cped as u32,
            track_id: track.to_owned(),
            instance_handle: 1,
            cue_idx,
            text: text.to_owned(),
            world_pos: Some([10.0, 20.0, 1.0]),
            original_name: "listening_ambient_01".to_owned(),
            role_hint: None,
            topics: Vec::new(),
            station_name: None,
            program_name: None,
            is_officer: false,
        }
    }

    #[test]
    fn multi_cue_merge_and_keys_churn_dedup() {
        let mut h = DialogueHistory::new();
        let cfg = LeonidaConfig::default();
        let t0 = Instant::now();

        assert!(h.record(obs(1, "trk_a", 0, "First part."), &cfg, t0));
        // Duplicate cue index (Keys churn) ignored.
        assert!(!h.record(
            obs(1, "trk_a", 0, "First part."),
            &cfg,
            t0 + Duration::from_millis(500)
        ));
        // Cue index advances -> merged into the same utterance bubble.
        assert!(h.record(
            obs(1, "trk_a", 1, "Second part."),
            &cfg,
            t0 + Duration::from_secs(2)
        ));

        let v = h.view(&cfg, t0 + Duration::from_secs(2));
        assert_eq!(v.groups.len(), 1);
        assert_eq!(v.groups[0].utterances.len(), 1);
        assert_eq!(v.groups[0].utterances[0].text, "First part. Second part.");
    }

    #[test]
    fn overlapping_topic_grouping_and_phone_isolation() {
        let mut h = DialogueHistory::new();
        let cfg = LeonidaConfig::default();
        let t0 = Instant::now();

        let mut a = obs(1, "t1", 0, "Topic A start");
        a.topics = vec![TopicRef {
            topic_id: 7,
            slot: 1,
            role: TopicRole::Initiator,
        }];
        a.world_pos = Some([0.0, 0.0, 0.0]);
        h.record(a, &cfg, t0);

        let mut phone = obs(2, "p1", 0, "Call me back");
        phone.original_name = "phone_male_01".to_owned();
        phone.world_pos = Some([1.0, 0.0, 0.0]);
        h.record(phone, &cfg, t0 + Duration::from_secs(1));

        // Second speaker shares topic 7 within 8m -> joins group 1 (not phone group).
        let mut b = obs(3, "t2", 0, "Topic A reply");
        b.topics = vec![TopicRef {
            topic_id: 7,
            slot: 2,
            role: TopicRole::Responder,
        }];
        b.world_pos = Some([7.0, 0.0, 0.0]);
        h.record(b, &cfg, t0 + Duration::from_secs(2));

        let v = h.view(&cfg, t0 + Duration::from_secs(3));
        assert_eq!(v.groups.len(), 2);
        // Phone call (older last utterance) sits above active street conversation.
        assert_eq!(v.groups[0].header_left, "PHONE CALL");
        assert_eq!(v.groups[0].utterances[0].speaker_label, "Caller");
        assert_eq!(v.groups[1].utterances.len(), 2);
        assert_eq!(v.groups[1].utterances[0].speaker_label, "Stranger 1");
        assert_eq!(v.groups[1].utterances[1].speaker_label, "Stranger 2");
    }

    #[test]
    fn cped_reuse_guard_allocates_new_speaker_on_voice_jump_or_silence() {
        let mut h = DialogueHistory::new();
        let cfg = LeonidaConfig::default();
        let t0 = Instant::now();

        h.record(obs(10, "t1", 0, "Hey"), &cfg, t0);
        // Same CPed, different voice_hash -> new Stranger label.
        let mut diff_voice = obs(10, "t2", 0, "Who are you?");
        diff_voice.voice_hash = 0xBBBB;
        h.record(diff_voice, &cfg, t0 + Duration::from_secs(1));

        // Same CPed & voice, jumped > 15m -> new Stranger label.
        let mut jumped = obs(10, "t3", 0, "Over here");
        jumped.world_pos = Some([100.0, 20.0, 1.0]);
        jumped.topics = vec![];
        // Attach to same group via matching topic id.
        let mut t_a = obs(10, "t4", 0, "Topic line");
        t_a.topics = vec![TopicRef {
            topic_id: 9,
            slot: 1,
            role: TopicRole::Initiator,
        }];
        let mut t_b = obs(10, "t5", 0, "Far line");
        t_b.world_pos = Some([28.0, 20.0, 1.0]);
        t_b.topics = vec![TopicRef {
            topic_id: 9,
            slot: 2,
            role: TopicRole::Responder,
        }];
        h.record(t_a, &cfg, t0 + Duration::from_secs(2));
        h.record(t_b, &cfg, t0 + Duration::from_secs(3));

        let v = h.view(&cfg, t0 + Duration::from_secs(4));
        assert_eq!(v.groups[0].utterances[0].speaker_label, "Stranger 1");
        assert_eq!(v.groups[0].utterances[1].speaker_label, "Stranger 2");

        // Same CPed after > 45s silence inside a sealed-free police group gets new label.
        let mut p1 = obs(99, "p1", 0, "Unit 1");
        p1.channel = HistoryChannel::Police;
        p1.role_hint = Some("Dispatch");
        h.record(p1, &cfg, t0 + Duration::from_secs(10));
        let mut p2 = obs(99, "p2", 0, "Unit 2");
        p2.channel = HistoryChannel::Police;
        p2.role_hint = Some("Dispatch");
        h.record(p2, &cfg, t0 + Duration::from_secs(25));
        let v_pol = h.view(&cfg, t0 + Duration::from_secs(26));
        assert!(v_pol.groups.iter().any(|g| g.channel == HistoryChannel::Police));
        let pol_g = v_pol
            .groups
            .iter()
            .find(|g| g.channel == HistoryChannel::Police)
            .unwrap();
        assert_eq!(pol_g.utterances.len(), 2);
        // Within 20s idle so same group, same speaker label because silence < 45s.
        assert_eq!(pol_g.utterances[0].speaker_label, "Dispatch");
        assert_eq!(pol_g.utterances[1].speaker_label, "Dispatch");

        // Force silence > 45s check directly on ConversationGroup.
        let mut g = ConversationGroup {
            id: 1,
            channel: HistoryChannel::Street,
            is_phone: false,
            header_left: "STREET".into(),
            station_name: None,
            program_name: None,
            topic_ids: vec![],
            centroid: None,
            pos_count: 0,
            last_seen_at: t0,
            sealed: false,
            speakers: vec![],
            next_speaker_id: 1,
            next_stranger_num: 1,
            role_counts: HashMap::new(),
            palette_idx: 0,
            phone_owner_cped: None,
        };
        let (_, l1, _) = g.assign_speaker(&obs(5, "a", 0, "Hi"), t0);
        let (_, l2, _) = g.assign_speaker(&obs(5, "b", 0, "Yo"), t0 + Duration::from_secs(46));
        assert_eq!(l1, "Stranger 1");
        assert_eq!(l2, "Stranger 2");
    }

    #[test]
    fn ring_buffer_cap_scroll_unseen_counter_and_scene_break() {
        let mut h = DialogueHistory::new();
        let mut cfg = LeonidaConfig::default();
        cfg.history.max_entries = 30;
        let t0 = Instant::now();

        for i in 0..40 {
            h.record(
                obs(1, &format!("trk_{i}"), 0, &format!("Line {i}")),
                &cfg,
                t0 + Duration::from_millis(i as u64 * 100),
            );
        }
        assert_eq!(h.utterances.len(), 30);

        h.open_panel(false);
        assert_eq!(
            h.keyboard_input(Chord { vk: 0x26, mods: 0 }, &cfg, t0),
            HistoryAction::Changed
        );
        assert!(!h.auto_follow);
        assert_eq!(h.scroll_offset_entries, 1);

        // New line while scrolled up bumps unseen counter.
        h.record(obs(1, "trk_41", 0, "New line"), &cfg, t0 + Duration::from_secs(5));
        assert_eq!(h.unseen_while_scrolled, 1);

        // End jumps back to live.
        h.keyboard_input(Chord { vk: 0x23, mods: 0 }, &cfg, t0 + Duration::from_secs(6));
        assert!(h.auto_follow);
        assert_eq!(h.unseen_while_scrolled, 0);
        assert_eq!(h.scroll_offset_entries, 0);

        // Scene break seals active groups.
        h.on_scene_break();
        h.record(
            obs(1, "trk_42", 0, "After teleport"),
            &cfg,
            t0 + Duration::from_secs(7),
        );
        let v = h.view(&cfg, t0 + Duration::from_secs(7));
        assert!(v.groups.len() >= 2);
        assert!(!v.groups[v.groups.len() - 2].is_live);
    }

    #[test]
    fn enlarged_clean_tabs_copy_and_close_controls() {
        let mut h = DialogueHistory::new();
        let cfg = LeonidaConfig::default();
        let t0 = Instant::now();
        h.record(obs(1, "t1", 0, "Hello Vice City"), &cfg, t0);
        h.open_panel(false);

        // '/' toggles enlarged on/off.
        h.keyboard_input(Chord { vk: 0xbf, mods: 0 }, &cfg, t0);
        assert!(h.enlarged);
        h.keyboard_input(Chord { vk: 0xbf, mods: 0 }, &cfg, t0);
        assert!(!h.enlarged);

        // L3 toggles enlarged on/off on controller.
        h.controller_input(ControllerButton::L3, t0);
        assert!(h.enlarged);
        assert!(h.using_controller);
        h.controller_input(ControllerButton::L3, t0);
        assert!(!h.enlarged);

        // Tab & Square toggle clean mode.
        h.keyboard_input(Chord { vk: 0x09, mods: 0 }, &cfg, t0);
        assert!(h.clean_mode);
        h.controller_input(ControllerButton::Square, t0);
        assert!(!h.clean_mode);

        // Tabs Q/E and L1/R1.
        h.keyboard_input(Chord { vk: 0x45, mods: 0 }, &cfg, t0);
        assert_eq!(h.active_tab, HistoryTab::Street);
        h.controller_input(ControllerButton::R1, t0);
        assert_eq!(h.active_tab, HistoryTab::Radio);
        h.controller_input(ControllerButton::L1, t0);
        assert_eq!(h.active_tab, HistoryTab::Street);
        h.keyboard_input(Chord { vk: 0x51, mods: 0 }, &cfg, t0);
        assert_eq!(h.active_tab, HistoryTab::All);

        // Copy via C and Triangle.
        match h.keyboard_input(Chord { vk: 0x43, mods: 0 }, &cfg, t0) {
            HistoryAction::CopyText(s) => {
                assert!(s.contains("[STREET]"));
                assert!(s.contains("Stranger 1: Hello Vice City"));
            }
            other => panic!("expected CopyText, got {other:?}"),
        }
        assert_eq!(h.view(&cfg, t0).toast.as_deref(), Some("Copied"));
        assert!(h.tick(t0 + TOAST_DURATION + Duration::from_millis(1)));
        assert!(h.view(&cfg, t0 + TOAST_DURATION + Duration::from_millis(1)).toast.is_none());

        match h.controller_input(ControllerButton::Triangle, t0) {
            HistoryAction::CopyText(s) => assert!(s.contains("Hello Vice City")),
            other => panic!("expected CopyText, got {other:?}"),
        }

        // Backtick / Esc / Circle close.
        assert_eq!(
            h.keyboard_input(Chord { vk: 0xc0, mods: 0 }, &cfg, t0),
            HistoryAction::Closed
        );
        assert!(!h.open);
        h.open_panel(false);
        assert_eq!(
            h.keyboard_input(Chord { vk: 0x1b, mods: 0 }, &cfg, t0),
            HistoryAction::Closed
        );
        assert!(!h.open);
        h.open_panel(true);
        assert_eq!(
            h.controller_input(ControllerButton::Circle, t0),
            HistoryAction::Closed
        );
        assert!(!h.open);
    }
}
