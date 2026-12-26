use leonida_core::{
    ChannelDisplayMode, ClothingSnapshot, DeploymentItem, MajorEventBanner, PoliceCaptionTrigger,
    PoliceHudState, PoliceLayoutConfig, PoliceSuspectCard, PoliceVisualState,
};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
struct DeploymentEntry {
    unit_label: String,
    stage: String,
    detail: Option<String>,
    age_sec: f32,
    direction: Option<String>,
    remaining_sec: f32,
    is_urgent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ThreatEvidence {
    Possible,
    PossibleDetail,
    Confirmed,
    ConfirmedDetail,
}

#[derive(Debug, Clone)]
struct ThreatTag {
    text: String,
    evidence: Option<ThreatEvidence>,
    age_sec: f32,
}

#[derive(Debug, Clone)]
struct TrackerReport {
    subject: Option<String>,
    label: String,
    age_sec: f32,
    follows_person: bool,
    possible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LocationKind {
    Unit,
    Incident,
    Suspect,
}

impl LocationKind {
    fn of(values: &Value) -> Self {
        match text_field(values, "role") {
            "police_destination" | "unit_destination" | "police_origin" | "roadblock_site" => {
                Self::Unit
            }
            "possible_incident_site" | "incident" | "incident_site" | "officer_casualty_site" => {
                Self::Incident
            }
            _ => Self::Suspect,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Mobility {
    subject: Option<String>,
    mode: String,
    color: String,
    modifier: String,
    model: String,
    class: String,
    era: String,
    description: String,
}

impl Mobility {
    fn on_foot(&self) -> bool {
        matches!(self.mode.as_str(), "foot" | "swimming" | "parachute")
    }

    fn label(&self) -> String {
        let mode = match self.mode.as_str() {
            "vehicle" | "car" => "Driving",
            "motorcycle" | "bicycle" => "Riding",
            "foot" => "On foot",
            "boat" | "water" => "By boat",
            "swimming" => "Swimming",
            "train" => "By train",
            "air" | "aircraft" | "airborne" => "Airborne",
            "parachute" => "Parachuting",
            _ => "",
        };
        let mut parts = Vec::new();
        for part in [
            mode,
            &self.color,
            &self.modifier,
            &self.era,
            &self.class,
            &self.model,
            &self.description,
        ] {
            if !part.is_empty() && !contains_cjk(part) && !parts.contains(&part) {
                parts.push(part);
            }
        }
        parts.join(" · ")
    }

    fn update(&mut self, values: &Value, replace: bool) -> Option<bool> {
        let mode = match text_field(values, "mode") {
            "on_foot" => "foot",
            "unknown" => "",
            other => other,
        };
        let vehicle = |m: &str| {
            matches!(
                m,
                "vehicle" | "car" | "motorcycle" | "bicycle" | "boat" | "aircraft" | "train"
            )
        };
        let old = self.mode.as_str();
        let switch = !old.is_empty()
            && !mode.is_empty()
            && mode != old
            && !(mode == "vehicle" && vehicle(old) || old == "vehicle" && vehicle(mode));
        let color = match text_field(values, "colorLabel") {
            "" => vehicle_color(text_field(values, "colorKey")).unwrap_or_default(),
            value => value,
        };
        let model = text_field(values, "model");
        let class = text_field(values, "vehicleClass");
        let subject = identified_subject(values);
        let conflict = [
            (&self.color, color),
            (&self.model, model),
            (&self.class, class),
        ]
        .iter()
        .any(|(prior, new)| !prior.is_empty() && !new.is_empty() && prior != new);
        let reset = replace
            || switch
            || conflict
            || mode == "foot"
            || different_subject(self.subject.as_deref(), subject);
        let description = match text_field(values, "description") {
            "" => text_field(values, "label"),
            value => value,
        };
        let modifier = text_field(values, "modifier");
        let era = text_field(values, "era");
        if [mode, color, model, class, description, modifier, era]
            .iter()
            .all(|s| s.is_empty())
        {
            return None;
        }
        if reset {
            *self = Self::default();
        }
        if let Some(subject) = subject {
            self.subject = Some(subject.to_owned());
        }
        for (field, value) in [
            (&mut self.color, color),
            (&mut self.modifier, modifier),
            (&mut self.era, era),
            (&mut self.class, class),
            (&mut self.model, model),
            (&mut self.description, description),
        ] {
            if !value.is_empty() {
                value.clone_into(field);
            }
        }
        if !mode.is_empty() && !(mode == "vehicle" && vehicle(&self.mode)) {
            mode.clone_into(&mut self.mode);
        }
        Some(reset)
    }
}

#[derive(Debug, Clone, Default)]
struct Suspect {
    subject: String,
    card: PoliceSuspectCard,
    appearance: BTreeMap<String, String>,
    clothing_types: BTreeMap<&'static str, String>,
    age_sec: f32,
}

#[derive(Debug, Clone)]
pub struct PoliceDispatchFsm {
    cfg: PoliceLayoutConfig,
    wanted_level: u8,
    visual_state: PoliceVisualState,
    visual_headline: String,
    candidate: bool,
    visual_age_sec: f32,
    mobility: Mobility,
    mobility_text: Option<String>,
    candidate_vehicle: bool,
    mobility_age_sec: f32,
    location_text: Option<String>,
    location_site: Option<String>,
    location_kind: LocationKind,
    location_possible: bool,
    location_age_sec: f32,
    tracker: Option<TrackerReport>,
    threat_tags: Vec<ThreatTag>,
    suspects_count_label: Option<String>,
    suspects: Vec<Suspect>,
    multiple_people: bool,
    count_age_sec: f32,
    deployments: Vec<DeploymentEntry>,
    major_event_title: String,
    major_event_detail: String,
    major_event_remaining_sec: f32,
    caption_source: String,
    caption_remaining_sec: f32,
    report_age_sec: f32,
    version: u64,
}

impl Default for PoliceDispatchFsm {
    fn default() -> Self {
        Self::new(PoliceLayoutConfig::default())
    }
}

impl PoliceDispatchFsm {
    pub fn new(cfg: PoliceLayoutConfig) -> Self {
        Self {
            cfg,
            wanted_level: 0,
            visual_state: PoliceVisualState::None,
            visual_headline: String::new(),
            candidate: false,
            visual_age_sec: 0.0,
            mobility: Mobility::default(),
            mobility_text: None,
            candidate_vehicle: false,
            mobility_age_sec: 0.0,
            location_text: None,
            location_site: None,
            location_kind: LocationKind::Suspect,
            location_possible: false,
            location_age_sec: 0.0,
            tracker: None,
            threat_tags: Vec::new(),
            suspects_count_label: None,
            suspects: Vec::new(),
            multiple_people: false,
            count_age_sec: 0.0,
            deployments: Vec::new(),
            major_event_title: String::new(),
            major_event_detail: String::new(),
            major_event_remaining_sec: 0.0,
            caption_source: String::new(),
            caption_remaining_sec: 0.0,
            report_age_sec: 0.0,
            version: 0,
        }
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn is_active(&self) -> bool {
        self.wanted_level > 0
            || self.caption_remaining_sec > 0.0
            || self.major_event_remaining_sec > 0.0
            || self.visual_state != PoliceVisualState::None
            || self.mobility_text.is_some()
            || self.location_text.is_some()
            || self.tracker.is_some()
            || !self.threat_tags.is_empty()
            || self.suspects_count_label.is_some()
            || !self.suspects.is_empty()
            || !self.deployments.is_empty()
    }

    #[inline]
    fn bump_version(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    pub fn set_config(&mut self, cfg: PoliceLayoutConfig) {
        if self.wanted_level == 0 && self.cfg.caption_trigger != cfg.caption_trigger {
            self.clear_caption();
        }
        if self.major_event_remaining_sec > 0.0
            && self.cfg.major_event_duration_sec != cfg.major_event_duration_sec
        {
            let elapsed = self.cfg.major_event_duration_sec - self.major_event_remaining_sec;
            self.major_event_remaining_sec = (cfg.major_event_duration_sec - elapsed).max(0.0);
        }
        self.cfg = cfg;
        self.bump_version();
    }

    /// End a pursuit immediately without interrupting subsequent ambient radio calls.
    pub fn set_wanted_level(&mut self, wanted_level: u8) {
        if self.wanted_level != wanted_level {
            if self.wanted_level > 0 && wanted_level == 0 {
                self.clear();
            }
            self.wanted_level = wanted_level;
            self.bump_version();
        }
    }

    fn clear_visual(&mut self) {
        self.visual_state = PoliceVisualState::None;
        self.visual_headline.clear();
        self.visual_age_sec = 0.0;
        self.candidate = false;
    }

    fn clear_mobility(&mut self) {
        self.mobility = Mobility::default();
        self.mobility_text = None;
        self.candidate_vehicle = false;
        self.mobility_age_sec = 0.0;
    }

    fn clear_vehicle_tracker(&mut self) {
        if self
            .tracker
            .as_ref()
            .is_some_and(|tracker| !tracker.follows_person)
        {
            self.tracker = None;
        }
    }

    fn retract_mobility(&mut self, values: &Value) {
        let subject = identified_subject(values);
        if !different_subject(self.mobility.subject.as_deref(), subject) {
            self.clear_mobility();
        }
        if !different_subject(
            self.tracker.as_ref().and_then(|t| t.subject.as_deref()),
            subject,
        ) {
            self.clear_vehicle_tracker();
        }
    }

    fn clear_location(&mut self) {
        self.location_text = None;
        self.location_site = None;
        self.location_age_sec = 0.0;
        self.location_possible = false;
        self.location_kind = LocationKind::Suspect;
    }

    fn clear_status(&mut self) {
        self.clear_visual();
        self.clear_mobility();
        self.clear_location();
        self.tracker = None;
        self.threat_tags.clear();
        self.suspects_count_label = None;
        self.suspects.clear();
        self.multiple_people = false;
        self.count_age_sec = 0.0;
        self.deployments.clear();
    }

    fn clear_event(&mut self) {
        self.major_event_title.clear();
        self.major_event_detail.clear();
        self.major_event_remaining_sec = 0.0;
    }

    fn clear_tactical(&mut self) {
        self.clear_status();
        self.clear_event();
        self.report_age_sec = 0.0;
    }

    pub fn clear(&mut self) {
        self.clear_tactical();
        self.clear_caption();
    }

    pub fn clear_caption(&mut self) {
        if !self.caption_source.is_empty() || self.caption_remaining_sec != 0.0 {
            self.caption_source.clear();
            self.caption_remaining_sec = 0.0;
            self.bump_version();
        }
    }

    /// Advance timers by `dt_sec`.
    pub fn tick(&mut self, dt_sec: f32) {
        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return;
        }
        let mut changed = false;
        let keep = self.cfg.keep_intel_until_clear;
        if self.wanted_level > 0 {
            self.report_age_sec += dt_sec;
        }
        if !keep && self.report_age_sec >= self.cfg.status_idle_timeout_sec {
            let had_status = self.visual_state != PoliceVisualState::None
                || self.mobility_text.is_some()
                || self.location_text.is_some()
                || self.tracker.is_some()
                || !self.threat_tags.is_empty()
                || self.suspects_count_label.is_some()
                || !self.suspects.is_empty()
                || !self.deployments.is_empty();
            if had_status {
                self.clear_status();
                changed = true;
            }
        }

        if self.visual_state != PoliceVisualState::None {
            self.visual_age_sec += dt_sec;
            if !keep && self.visual_age_sec >= self.cfg.fact_expire_sec {
                self.clear_visual();
                changed = true;
            }
        }

        if self.mobility_text.is_some() {
            self.mobility_age_sec += dt_sec;
            if !keep && self.mobility_age_sec >= self.cfg.fact_expire_sec {
                self.clear_mobility();
                changed = true;
            }
        }

        if self.location_text.is_some() {
            self.location_age_sec += dt_sec;
            if !keep && self.location_age_sec >= self.cfg.fact_expire_sec {
                self.clear_location();
                changed = true;
            }
        }

        if let Some(tracker) = &mut self.tracker {
            tracker.age_sec += dt_sec;
            if !keep && tracker.age_sec >= self.cfg.fact_expire_sec {
                self.tracker = None;
                changed = true;
            }
        }

        let before_threats = self.threat_tags.len();
        self.threat_tags.retain_mut(|tag| {
            tag.age_sec += dt_sec;
            keep || tag.age_sec < self.cfg.fact_expire_sec
        });
        changed |= self.threat_tags.len() != before_threats;

        let before_suspects = self.suspects.len();
        self.suspects.retain_mut(|person| {
            person.age_sec += dt_sec;
            keep || person.age_sec < self.cfg.fact_expire_sec
        });
        changed |= self.suspects.len() != before_suspects;

        if self.suspects_count_label.is_some() {
            self.count_age_sec += dt_sec;
            if !keep && self.count_age_sec >= self.cfg.fact_expire_sec {
                self.suspects_count_label = None;
                changed = true;
            }
        }

        let before_deps = self.deployments.len();
        self.deployments.retain_mut(|d| {
            d.age_sec += dt_sec;
            d.remaining_sec = (d.remaining_sec - dt_sec).max(0.0);
            keep || d.remaining_sec > 0.0
        });
        changed |= self.deployments.len() != before_deps;

        if self.major_event_remaining_sec > 0.0 {
            self.major_event_remaining_sec = (self.major_event_remaining_sec - dt_sec).max(0.0);
            if self.major_event_remaining_sec == 0.0 {
                changed = true;
            }
        }

        if self.caption_remaining_sec > 0.0 {
            self.caption_remaining_sec = (self.caption_remaining_sec - dt_sec).max(0.0);
            if self.caption_remaining_sec == 0.0 {
                self.clear_caption();
                changed = true;
            }
        }
        if changed {
            self.bump_version();
        }
    }

    pub fn set_caption(&mut self, source: &str, remaining_sec: f32) {
        let src = source.trim();
        if remaining_sec.is_finite() && remaining_sec > 0.0 && !src.is_empty() {
            if self.caption_source != src {
                src.clone_into(&mut self.caption_source);
                self.bump_version();
            } else if self.caption_remaining_sec <= 0.0 {
                self.bump_version();
            }
            self.caption_remaining_sec = remaining_sec;
        }
    }

    /// Apply a `ui_annotation` JSON payload (from `police-metadata.sqlite` or live dispatch event)
    /// plus optional English subtitle caption text and duration.
    pub fn apply_annotation(
        &mut self,
        ui_annotation_json: &str,
        caption_source: Option<&str>,
        caption_duration_sec: f32,
    ) {
        if self.wanted_level == 0 && self.cfg.caption_trigger != PoliceCaptionTrigger::Always {
            return;
        }
        self.set_caption(
            caption_source.unwrap_or_default(),
            caption_duration_sec.max(1.5),
        );
        if self.wanted_level == 0 {
            return;
        }
        self.bump_version();
        let Ok(v) = serde_json::from_str::<Value>(ui_annotation_json) else {
            return;
        };

        // Support both full `audio_metadata.metadata_json` wrapper (`{ "ui_annotation": { "effects": [...] } }`)
        // and direct `ui_annotation` / legacy flat JSON payloads.
        let document = &v;
        let v = document.get("ui_annotation").unwrap_or(document);
        if v["ui_relevance"]
            .as_str()
            .is_some_and(|kind| kind != "update")
            || v["review_status"]
                .as_str()
                .is_some_and(|status| status != "accepted")
        {
            return;
        }
        if let Some(effects) = v.get("effects").and_then(|x| x.as_array()) {
            let report = VerifiedReport::new(document);
            let effects = if effects.is_empty() {
                report
                    .and_then(VerifiedReport::contextual_effects)
                    .unwrap_or_default()
            } else {
                effects
            };
            if !effects.is_empty() {
                self.apply_structured_effects(effects, report);
            }
            return;
        }

        if v.get("clear").and_then(|x| x.as_bool()) == Some(true) {
            self.clear_tactical();
            return;
        }
        if let Some(vis) = v.get("visual") {
            let state = match text_field(vis, "state") {
                "confirmed" | "visual_confirmed" => Some(PoliceVisualState::VisualConfirmed),
                "lost" | "visual_lost" => Some(PoliceVisualState::VisualLost),
                "searching" if !text_field(vis, "headline").is_empty() => {
                    Some(PoliceVisualState::Searching)
                }
                _ => None,
            };
            if let Some(state) = state {
                self.candidate = false;
                self.visual_state = state;
                self.visual_age_sec = 0.0;
                self.report_age_sec = 0.0;
                self.visual_headline = text_field(vis, "headline").to_owned();
            }
        }

        let mob = text_field(v, "mobility");
        if !mob.is_empty() {
            self.clear_mobility();
            self.mobility_text = Some(mob.to_owned());
            self.report_age_sec = 0.0;
        }

        let loc = text_field(v, "location");
        if !loc.is_empty() {
            self.clear_location();
            self.location_text = Some(loc.to_owned());
            self.report_age_sec = 0.0;
        }

        if let Some(tags) = v.get("threat_tags").and_then(|x| x.as_array()) {
            for t in tags.iter().filter_map(|x| x.as_str()) {
                self.record_threat(t.trim().to_owned(), None);
            }
        }

        let cnt = text_field(v, "suspects_count_label");
        if !cnt.is_empty() {
            self.suspects_count_label = Some(cnt.to_owned());
            self.report_age_sec = 0.0;
            self.count_age_sec = 0.0;
        }

        if let Some(arr) = v.get("suspects").and_then(|x| x.as_array()) {
            let people: Vec<_> = arr
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let clothing = s.get("clothing").map(parse_clothing).unwrap_or_default();
                    let card = PoliceSuspectCard {
                        label: s
                            .get("label")
                            .and_then(|x| x.as_str())
                            .unwrap_or_default()
                            .to_string(),
                        appearance: s
                            .get("appearance")
                            .and_then(|x| x.as_str())
                            .unwrap_or_default()
                            .to_string(),
                        clothing,
                    };
                    Suspect {
                        subject: format!("legacy_{i}"),
                        card,
                        ..Default::default()
                    }
                })
                .filter(|person| {
                    !person.card.label.trim().is_empty() || !empty_suspect(&person.card)
                })
                .collect();
            if !people.is_empty() {
                self.suspects = people;
                self.multiple_people = self.suspects.len() > 1;
                self.report_age_sec = 0.0;
            }
        }

        if let Some(deps) = v.get("deployments").and_then(|x| x.as_array()) {
            for d in deps {
                let unit = d
                    .get("unit_label")
                    .and_then(|x| x.as_str())
                    .unwrap_or_default()
                    .to_string();
                let stage = d
                    .get("stage_label")
                    .and_then(|x| x.as_str())
                    .unwrap_or_default()
                    .to_string();
                let direction = d
                    .get("direction")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string());
                let is_urgent = d
                    .get("is_urgent")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);

                self.record_deployment(unit, stage, None, direction, is_urgent);
            }
        }

        if let Some(me) = v.get("major_event") {
            let title = me.get("title").and_then(|x| x.as_str()).unwrap_or_default();
            let detail = me
                .get("detail")
                .and_then(|x| x.as_str())
                .unwrap_or_default();
            self.show_event(title, detail);
        }
    }

    fn show_event(&mut self, title: &str, detail: &str) {
        let title = title.trim();
        let detail = detail.trim();
        let detail = if title == detail { "" } else { detail };
        if (title.is_empty() && detail.is_empty())
            || (self.major_event_remaining_sec > 0.0
                && self.major_event_title == title
                && self.major_event_detail == detail)
        {
            return;
        }
        self.report_age_sec = 0.0;
        self.major_event_title = title.to_owned();
        self.major_event_detail = detail.to_owned();
        self.major_event_remaining_sec = self.cfg.major_event_duration_sec;
    }

    fn record_threat(&mut self, text: String, evidence: Option<ThreatEvidence>) {
        if text.is_empty() {
            return;
        }
        if let Some(rank) = evidence {
            if self.threat_tags.iter().any(|tag| tag.evidence > Some(rank)) {
                return;
            }
            self.threat_tags
                .retain(|tag| tag.evidence.is_none_or(|level| level >= rank));
        }
        self.report_age_sec = 0.0;
        if let Some(old) = self.threat_tags.iter_mut().find(|tag| tag.text == text) {
            old.age_sec = 0.0;
            old.evidence = evidence.or(old.evidence);
        } else {
            self.threat_tags.push(ThreatTag {
                text,
                evidence,
                age_sec: 0.0,
            });
        }
    }

    fn update_threat(&mut self, values: &Value, possible: bool) {
        let possible = possible || values["certainty"] == "suspected";
        let label = text_field(values, "label");
        let general = matches!(label, "武装嫌犯" | "可能携带武器" | "确认持械" | "持械人员");
        let class = text_field(values, "weaponClass");
        let description = text_field(values, "description");
        let details = [class, description];
        if !general || details.iter().all(|d| d.is_empty() || *d == label) {
            let rank = if possible {
                ThreatEvidence::Possible
            } else {
                ThreatEvidence::Confirmed
            };
            self.record_threat(qualified(label, possible), general.then_some(rank));
        }
        for detail in details {
            if detail.is_empty() || detail == label {
                continue;
            }
            let rank = if possible {
                ThreatEvidence::PossibleDetail
            } else {
                ThreatEvidence::ConfirmedDetail
            };
            self.record_threat(
                qualified(detail, possible),
                (general || !class.is_empty()).then_some(rank),
            );
        }
    }

    fn record_deployment(
        &mut self,
        unit: String,
        stage: String,
        detail: Option<String>,
        direction: Option<String>,
        is_urgent: bool,
    ) {
        if unit.trim().is_empty() {
            return;
        }
        let lifetime = self.cfg.deployment_duration_sec;
        if let Some(existing) = self.deployments.iter_mut().find(|e| e.unit_label == unit) {
            if matches!(
                stage.as_str(),
                "requested" | "ordered" | "authorized" | "expected"
            ) && matches!(
                existing.stage.as_str(),
                "dispatched" | "en_route" | "arriving" | "on_scene" | "deploying" | "deployed"
            ) {
                return;
            }
            if direction.is_some() || existing.stage != stage {
                existing.direction = direction;
            }
            existing.detail = detail;
            existing.stage = stage;
            existing.is_urgent = is_urgent;
            existing.age_sec = 0.0;
            existing.remaining_sec = lifetime;
        } else {
            self.deployments.push(DeploymentEntry {
                unit_label: unit,
                stage,
                detail,
                direction,
                age_sec: 0.0,
                remaining_sec: lifetime,
                is_urgent,
            });
        }
        self.report_age_sec = 0.0;
    }

    fn apply_structured_effects(&mut self, effects: &[Value], report: Option<VerifiedReport<'_>>) {
        let assignment = assignment_place(effects);
        let mut tracker_updated = false;
        let mut reported_vehicle_subject = None;
        let sole_subject = self.sole_subject(effects);
        for eff in effects {
            let target = eff
                .get("target")
                .and_then(|x| x.as_str())
                .unwrap_or_default();
            let op = operation(eff);
            let vals = eff.get("values");
            let qualifiers = &eff["qualifiers"];
            let possible = qualifiers["certainty"] == "possible";
            let historical = qualifiers["time_scope"] == "historical";
            if (op == "clear" && qualifiers["time_scope"] == "future")
                || ((op == "clear" || target == "wantedPhase") && (historical || possible))
                || (matches!(target, "visual" | "majorEvent" | "threat") && historical)
            {
                continue;
            }
            if (qualifiers["time_scope"] == "future" && target != "deployment")
                || (matches!(
                    target,
                    "appearance"
                        | "clothing"
                        | "suspects"
                        | "mobility"
                        | "threat"
                        | "tracker"
                        | "visual"
                ) && !suspect_fact(eff))
            {
                continue;
            }

            match target {
                "clear" if op == "clear" => {
                    let values = &eff["values"];
                    if text_field(values, "reference").starts_with("speaker_") {
                        continue;
                    }
                    let scope = &values["scope"];
                    let scopes = scope
                        .as_array()
                        .map_or(std::slice::from_ref(scope), Vec::as_slice);
                    if values["all"] == true
                        || scopes.iter().any(|v| {
                            matches!(v.as_str(), Some("all" | "pursuit" | "all_police_hud"))
                        })
                    {
                        self.clear_tactical();
                        return;
                    }
                    self.retract(values, scopes, sole_subject.as_deref());
                }
                "tracker" => {
                    if op == "clear" {
                        self.tracker = None;
                        continue;
                    }
                    if historical
                        || (possible
                            && self.tracker.as_ref().is_some_and(|prior| {
                                !prior.possible && prior.age_sec < self.cfg.fact_expire_sec
                            }))
                    {
                        continue;
                    }
                    let values = &eff["values"];
                    let label = match text_field(values, "label") {
                        "" => match text_field(values, "state") {
                            "lost" => "Tracker lost",
                            "restored" => "Tracker restored",
                            "active" => "Tracker active",
                            _ => continue,
                        },
                        label if !contains_cjk(label) => label,
                        _ => match text_field(values, "state") {
                            "lost" => "Tracker lost",
                            "restored" => "Tracker restored",
                            "active" => "Tracker active",
                            _ => continue,
                        },
                    };
                    let follows_person = match text_field(values, "trackedObject") {
                        "person" | "suspect" => true,
                        "" => self.tracker.as_ref().is_some_and(|old| old.follows_person),
                        _ => false,
                    };
                    self.tracker = Some(TrackerReport {
                        subject: identified_subject(values)
                            .or(reported_vehicle_subject)
                            .map(str::to_owned),
                        label: qualified(label, possible),
                        age_sec: 0.0,
                        follows_person,
                        possible,
                    });
                    self.report_age_sec = 0.0;
                    tracker_updated = true;
                }
                "visual" => {
                    if op == "clear" {
                        self.clear_visual();
                    } else if let Some(st) =
                        vals.and_then(|v| v.get("state")).and_then(|x| x.as_str())
                    {
                        if possible && matches!(st, "lost" | "visual_lost") {
                            continue;
                        }
                        let st = if possible
                            && matches!(
                                st,
                                "visual"
                                    | "regained"
                                    | "confirmed"
                                    | "sighted"
                                    | "visual_confirmed"
                                    | "locked"
                                    | "reported"
                            ) {
                            "suspected"
                        } else {
                            st
                        };
                        let candidate = matches!(st, "reported" | "suspected");
                        if candidate
                            && self.visual_age_sec < self.cfg.fact_expire_sec
                            && matches!(
                                self.visual_state,
                                PoliceVisualState::VisualConfirmed | PoliceVisualState::VisualLost
                            )
                        {
                            continue;
                        }
                        let (next_state, headline) = match st {
                            "visual" | "regained" | "confirmed" | "sighted"
                            | "visual_confirmed" | "locked" => {
                                (PoliceVisualState::VisualConfirmed, "Visual confirmed")
                            }
                            "lost" | "visual_lost" => {
                                (PoliceVisualState::VisualLost, "Visual lost")
                            }
                            "reported" => (PoliceVisualState::Searching, "Sighting reported"),
                            "suspected" => (PoliceVisualState::Searching, "Possible sighting"),
                            _ => continue,
                        };
                        self.candidate = candidate;
                        self.report_age_sec = 0.0;
                        self.visual_state = next_state;
                        self.visual_headline = if st == "suspected" {
                            report
                                .and_then(VerifiedReport::suspected_incident)
                                .unwrap_or_else(|| headline.to_owned())
                        } else {
                            headline.to_owned()
                        };
                        self.visual_age_sec = 0.0;
                    }
                }
                "location" => {
                    if op == "clear" {
                        self.clear_location();
                    } else if let Some(v) = vals {
                        let kind = LocationKind::of(v);
                        let possible = possible
                            || matches!(
                                text_field(v, "role"),
                                "possible_sighting" | "possible_incident_site"
                            );
                        if (kind == LocationKind::Unit && (assignment.is_some() || historical))
                            || (self.location_text.is_some()
                                && (historical
                                    || kind < self.location_kind
                                    || (kind == self.location_kind
                                        && possible
                                        && !self.location_possible
                                        && self.location_age_sec < self.cfg.fact_expire_sec)))
                        {
                            continue;
                        }
                        let site = text_field(v, "place");
                        let place = place_text(v);
                        if place.is_empty() {
                            continue;
                        }
                        if site.is_empty()
                            && matches!(
                                text_field(v, "role"),
                                "route" | "lane" | "suspect_travel_direction"
                            )
                        {
                            if let Some(prior) = &self.location_site {
                                self.location_text =
                                    Some(format!("{prior} · {}", qualified(&place, possible)));
                                self.report_age_sec = 0.0;
                                continue;
                            }
                        }
                        self.location_site = (kind == LocationKind::Suspect && !site.is_empty())
                            .then(|| location_report(v, site, possible, historical));
                        self.location_text = Some(location_report(v, &place, possible, historical));
                        self.location_age_sec = 0.0;
                        self.location_possible = possible;
                        self.location_kind = kind;
                        self.report_age_sec = 0.0;
                    }
                }
                "mobility" => {
                    if op == "clear" {
                        self.retract_mobility(&eff["values"]);
                    } else if let Some(v) = vals {
                        if self.mobility_text.is_some()
                            && (historical
                                || (possible
                                    && !self.candidate_vehicle
                                    && self.mobility_age_sec < self.cfg.fact_expire_sec))
                        {
                            continue;
                        }
                        let replace = op == "replace" || v["newVehicle"] == true;
                        let evidence_changed =
                            self.mobility_text.is_some() && self.candidate_vehicle != possible;
                        let Some(reset) = self.mobility.update(v, replace || evidence_changed)
                        else {
                            if replace {
                                self.retract_mobility(v);
                            }
                            continue;
                        };
                        reported_vehicle_subject = identified_subject(v);
                        let tracker_subject =
                            self.tracker.as_ref().and_then(|t| t.subject.as_deref());
                        if self.mobility.on_foot()
                            || (reset && !tracker_updated)
                            || different_subject(tracker_subject, reported_vehicle_subject)
                        {
                            self.clear_vehicle_tracker();
                        }
                        let text = self.mobility.label();
                        if text.is_empty() {
                            self.clear_mobility();
                            continue;
                        }
                        self.mobility_text = Some(qualified(&text, possible));
                        self.candidate_vehicle = possible;
                        self.mobility_age_sec = 0.0;
                        self.report_age_sec = 0.0;
                    }
                }
                "threat" => {
                    if op == "clear" {
                        self.threat_tags.clear();
                    } else if let Some(v) = vals {
                        self.update_threat(v, possible);
                    }
                }
                "suspects" => {
                    if op == "clear" {
                        self.suspects_count_label = None;
                    } else if let Some(lbl) =
                        vals.and_then(|v| v.get("label")).and_then(|x| x.as_str())
                    {
                        if !lbl.is_empty() {
                            self.report_age_sec = 0.0;
                            self.suspects_count_label = Some(qualified(lbl, possible));
                            self.count_age_sec = 0.0;
                        }
                    }
                }
                "clothing" | "appearance" => {
                    let person = subject_id(&eff["values"]);
                    let subject = if person == "unattributed" {
                        sole_subject.as_deref().unwrap_or(person)
                    } else {
                        person
                    };
                    if subject != "inherit_composed_subject" && !historical {
                        self.update_person(
                            subject,
                            target,
                            &eff["values"],
                            op == "clear",
                            possible,
                        );
                    }
                }
                "deployment" => {
                    if op == "clear" && text_field(&eff["values"], "unit").is_empty() {
                        if eff["values"]["all"] == true {
                            self.deployments.clear();
                        }
                        continue;
                    }
                    if let Some(v) = vals {
                        let unit = v
                            .get("unit")
                            .and_then(|x| x.as_str())
                            .unwrap_or_default()
                            .to_string();
                        let stage_raw = text_field(v, "stage");
                        if op != "clear"
                            && (historical
                                || matches!(
                                    text_field(v, "instanceScope"),
                                    "single_unspecified" | "multiple_subset"
                                )
                                || (qualifiers["time_scope"] == "future"
                                    && !matches!(
                                        stage_raw,
                                        "ordered" | "requested" | "expected" | "authorized"
                                    ))
                                || (matches!(stage_raw, "reported" | "")
                                    && text_field(v, "label").is_empty()))
                        {
                            continue;
                        }
                        if op == "clear" || matches!(stage_raw, "withdrawn" | "unavailable") {
                            self.deployments.retain(|d| d.unit_label != unit);
                            continue;
                        }
                        let stage = stage_raw.to_owned();
                        let direction = v
                            .get("direction")
                            .and_then(|x| x.as_str())
                            .map(|s| s.to_string());
                        let is_urgent = matches!(stage_raw, "arrived" | "on_scene" | "deployed")
                            || unit.contains("SWAT")
                            || unit.contains("特警")
                            || unit.contains("直升机");
                        let mut detail = v
                            .get("label")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|label| !label.is_empty() && *label != unit)
                            .map(str::to_owned);
                        if possible && !matches!(stage_raw, "expected" | "requested") {
                            detail = Some(qualified(
                                detail
                                    .as_deref()
                                    .unwrap_or_else(|| deployment_label(stage_raw)),
                                true,
                            ));
                        }
                        self.record_deployment(
                            unit,
                            stage,
                            detail,
                            direction.or_else(|| assignment.clone()),
                            is_urgent,
                        );
                    }
                }
                "majorEvent" => {
                    if op == "clear" {
                        self.clear_event();
                    } else if let Some(v) = vals {
                        let kind = text_field(v, "kind");
                        let title = match (kind, text_field(v, "label")) {
                            ("officer_down", "" | "警员倒地")
                                if report.and_then(VerifiedReport::rule)
                                    == Some("dispatch: multiple officers down") =>
                            {
                                "Multiple officers down"
                            }
                            ("officer_down", "") => "Officer down",
                            ("officer_injured", "") => "Officer injured",
                            ("officer_killed", "") => "Officer killed",
                            ("officer_down", "警员倒地") => "Officer down",
                            (_, title) => title,
                        };
                        let detail = [text_field(v, "detail"), text_field(v, "unit")]
                            .into_iter()
                            .find(|s| !s.is_empty() && *s != title && !contains_cjk(s))
                            .unwrap_or_default();
                        let detail = if qualifiers["evidence_source"] == "witness"
                            && !detail.contains("Caller report")
                        {
                            if detail.is_empty() {
                                "Caller report".to_owned()
                            } else {
                                format!("Caller report · {detail}")
                            }
                        } else {
                            detail.to_owned()
                        };
                        let title = if contains_cjk(title) { "" } else { title };
                        self.show_event(&qualified(title, possible), &detail);
                    }
                }
                _ => {}
            }
        }
    }

    fn retract(&mut self, values: &Value, scopes: &[Value], sole_subject: Option<&str>) {
        for name in scopes.iter().filter_map(Value::as_str) {
            match name {
                "threat" => self.threat_tags.clear(),
                "majorEvent" => self.clear_event(),
                "location" => self.clear_location(),
                "tracker" => self.tracker = None,
                "suspects" => self.suspects_count_label = None,
                "mobility" => self.retract_mobility(values),
                "appearance" | "clothing" => {
                    let subject = values.get("subjectId").map(|_| subject_id(values));
                    for person in &mut self.suspects {
                        if subject.is_some_and(|s| s != person.subject) {
                            continue;
                        }
                        if name == "appearance" {
                            person.appearance.clear();
                            person.card.appearance.clear();
                        } else {
                            person.card.clothing = ClothingSnapshot::default();
                            person.clothing_types.clear();
                        }
                    }
                    self.suspects.retain(|s| !empty_suspect(&s.card));
                }
                "deployment" => {
                    if let Some(unit) = values["unit"].as_str() {
                        self.deployments.retain(|d| d.unit_label != unit);
                    }
                }
                "visual"
                    if self.visual_state != PoliceVisualState::VisualConfirmed
                        || values["reference"].is_string() =>
                {
                    self.clear_visual()
                }
                "visual.candidate_match" | "suspected_visual" if self.candidate => {
                    self.clear_visual()
                }
                "vehicle" | "suspect_vehicle" if !self.mobility.on_foot() => {
                    self.retract_mobility(values);
                }
                "mobility.candidate_vehicle_match" if self.candidate_vehicle => {
                    self.retract_mobility(values)
                }
                "appearance.name" | "appearance.identityConfirmed" => {
                    let subject = if !text_field(values, "subjectId").is_empty() {
                        subject_id(values)
                    } else if self.multiple_people {
                        continue;
                    } else {
                        sole_subject.unwrap_or("unattributed")
                    };
                    if let Some(person) = self.suspects.iter_mut().find(|s| s.subject == subject) {
                        if person.appearance.remove("name").is_some() {
                            person.sync_appearance();
                            self.suspects.retain(|s| !empty_suspect(&s.card));
                        }
                    }
                }
                _ => {
                    if let Some(stage) = name.strip_prefix("deployment.") {
                        let unit = values["unit"].as_str();
                        self.deployments.retain(|d| {
                            d.stage != stage || unit.is_some_and(|unit| unit != d.unit_label)
                        });
                    }
                }
            }
        }
    }

    fn sole_subject(&mut self, effects: &[Value]) -> Option<String> {
        if self.multiple_people {
            return None;
        }
        let mut known = self
            .suspects
            .iter()
            .map(|s| s.subject.as_str())
            .find(|&id| id != "unattributed");
        for effect in effects {
            if effect["operation"] == "clear"
                || effect["op"] == "clear"
                || matches!(
                    effect["qualifiers"]["time_scope"].as_str(),
                    Some("future" | "historical")
                )
                || !suspect_fact(effect)
            {
                continue;
            }
            let values = &effect["values"];
            if effect["target"] == "suspects"
                && matches!(values["state"].as_str(), Some("multiple" | "split"))
            {
                self.multiple_people = true;
                return None;
            }
            if !matches!(effect["target"].as_str(), Some("appearance" | "clothing")) {
                continue;
            }
            let id = subject_id(values);
            if matches!(id, "unattributed" | "inherit_composed_subject") {
                continue;
            }
            if id == "additional" || known.is_some_and(|prior| prior != id) {
                self.multiple_people = true;
                return None;
            }
            known = Some(id);
        }
        let id = known?.to_owned();
        if let [person] = self.suspects.as_mut_slice() {
            if person.subject == "unattributed" {
                person.subject.clone_from(&id);
            }
        }
        Some(id)
    }

    fn update_person(
        &mut self,
        subject: &str,
        target: &str,
        values: &Value,
        clear: bool,
        possible: bool,
    ) {
        let index = match self.suspects.iter().position(|s| s.subject == subject) {
            Some(i) => i,
            None if clear => return,
            None => {
                let i = self
                    .suspects
                    .partition_point(|s| s.subject.as_str() < subject);
                self.suspects.insert(
                    i,
                    Suspect {
                        subject: subject.to_owned(),
                        ..Default::default()
                    },
                );
                i
            }
        };
        let person = &mut self.suspects[index];
        if target == "clothing" {
            person.update_clothing(values, clear, possible);
        } else {
            person.update_appearance(values, clear, possible);
        }
        if empty_suspect(&person.card) {
            self.suspects.remove(index);
        } else if !clear && person.age_sec == 0.0 {
            self.report_age_sec = 0.0;
        }
    }

    pub fn snapshot(&self) -> PoliceHudState {
        let enabled = self.cfg.display != ChannelDisplayMode::Off;
        let wanted = enabled && self.wanted_level > 0;
        let major_visible =
            wanted && self.cfg.show_major_event_banner && self.major_event_remaining_sec > 0.0;
        let caption_visible = enabled && self.cfg.show_caption && self.caption_remaining_sec > 0.0;
        let clean_opt = |opt: &Option<String>| {
            opt.as_deref()
                .map(clean_english)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let major_title = clean_english(&self.major_event_title).to_owned();
        let major_detail = clean_english(&self.major_event_detail).to_owned();
        let major_visible = major_visible && (!major_title.is_empty() || !major_detail.is_empty());
        let mut state = PoliceHudState {
            visible: major_visible || caption_visible,
            wanted_level: self.wanted_level,
            visual_state: self.visual_state,
            visual_headline: clean_english(&self.visual_headline).to_owned(),
            visual_age_sec: self.visual_age_sec,
            report_age_sec: self.report_age_sec,
            mobility_text: clean_opt(&self.mobility_text),
            mobility_age_sec: self.mobility_age_sec,
            tracker_age_sec: self.tracker.as_ref().map_or(0.0, |t| t.age_sec),
            location_text: clean_opt(&self.location_text),
            location_age_sec: self.location_age_sec,
            tracker_text: self
                .tracker
                .as_ref()
                .map(|t| clean_english(&t.label))
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            threat_tags: self
                .threat_tags
                .iter()
                .map(|tag| clean_english(&tag.text))
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            suspects_count_label: clean_opt(&self.suspects_count_label),
            suspects: self
                .suspects
                .iter()
                .map(|s| s.snapshot(self.suspects.len() > 1))
                .collect(),
            deployments: self
                .deployments
                .iter()
                .filter_map(|d| {
                    let unit_label = clean_english(&d.unit_label);
                    if unit_label.is_empty() {
                        return None;
                    }
                    let stage_label = d
                        .detail
                        .as_deref()
                        .map(clean_english)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| deployment_label(&d.stage))
                        .to_owned();
                    let direction = d
                        .direction
                        .as_deref()
                        .map(clean_english)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    Some(DeploymentItem {
                        unit_label: unit_label.to_owned(),
                        stage_label,
                        age_sec: d.age_sec,
                        direction,
                        remaining_sec: d.remaining_sec,
                        is_urgent: d.is_urgent && d.remaining_sec > 0.0,
                    })
                })
                .collect(),
            major_event: MajorEventBanner {
                visible: major_visible,
                title: major_title,
                detail: major_detail,
                alpha: if major_visible { 1.0 } else { 0.0 },
            },
            caption_source: self.caption_source.clone(),
            caption_visible,
            card_alpha: 0.0,
            caption_alpha: if caption_visible { 1.0 } else { 0.0 },
        };
        if wanted && self.cfg.show_status_card && state.has_dispatch_facts() {
            state.card_alpha = 1.0;
            state.visible = true;
        }
        state
    }
}

fn operation(effect: &Value) -> &str {
    effect
        .get("operation")
        .or_else(|| effect.get("op"))
        .and_then(Value::as_str)
        .unwrap_or("set")
}

fn identified_subject(values: &Value) -> Option<&str> {
    match subject_id(values) {
        "unattributed" | "inherit_composed_subject" => None,
        id => Some(id),
    }
}

fn different_subject(before: Option<&str>, after: Option<&str>) -> bool {
    matches!((before, after), (Some(a), Some(b)) if a != b)
}

fn contains_cjk(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c,
            '\u{3000}'..='\u{303F}'
                | '\u{3400}'..='\u{4DBF}'
                | '\u{4E00}'..='\u{9FFF}'
                | '\u{FF00}'..='\u{FFEF}'
        )
    })
}

fn clean_english(s: &str) -> &str {
    let trimmed = s.trim();
    if contains_cjk(trimmed) {
        ""
    } else {
        trimmed
    }
}

fn place_text(values: &Value) -> String {
    let direction = values["direction"].as_str().unwrap_or_default().trim();
    let direction = match direction {
        "east" => "Eastbound",
        "south" => "Southbound",
        "west" => "Westbound",
        "north" => "Northbound",
        "near" => "Near",
        "past" => "Past",
        other => clean_english(other),
    };
    let place = clean_english(values["place"].as_str().unwrap_or_default());
    [place, direction]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn location_report(values: &Value, place: &str, possible: bool, historical: bool) -> String {
    let role = match values["role"].as_str().unwrap_or_default() {
        "possible_incident_site" => "Possible incident",
        "possible_sighting" => "Possible sighting",
        "last_seen" | "last_reported_vicinity" | "recorded_sighting" => "Last seen",
        "passed_landmark" => "Past",
        "departed_from" => "Departed",
        "suspect_destination" => "Heading to",
        "camera_sighting" => "Camera sighting",
        "last_seen_vehicle_site" => "Vehicle spotted",
        "abandoned_vehicle_site" => "Abandoned vehicle",
        "incident" | "incident_site" => "Incident",
        "officer_casualty_site" => "Casualty site",
        "police_origin" => "Unit staging",
        "police_destination" | "unit_destination" => "Responding to",
        "roadblock_site" => "Roadblock",
        _ if possible => "Possible",
        _ if historical => "Prior",
        _ => "",
    };
    if role.is_empty() {
        place.to_owned()
    } else {
        format!("{} {}", qualified(role, possible), place)
    }
}

fn assignment_place(effects: &[Value]) -> Option<String> {
    let mut deployments = effects.iter().filter(|e| {
        e["target"] == "deployment"
            && operation(e) != "clear"
            && e["qualifiers"]["time_scope"] != "historical"
    });
    let deployment = deployments.next()?;
    let future = deployment["qualifiers"]["time_scope"] == "future";
    if deployments.next().is_some()
        || (future
            && !matches!(
                text_field(&deployment["values"], "stage"),
                "ordered" | "requested" | "expected" | "authorized"
            ))
    {
        return None;
    }
    let mut places = effects.iter().filter(|e| {
        e["target"] == "location"
            && operation(e) != "clear"
            && e["qualifiers"]["time_scope"] != "historical"
            && ((e["qualifiers"]["time_scope"] == "future") == future
                || (future
                    && e["qualifiers"]["time_scope"] == "current"
                    && matches!(
                        text_field(&e["values"], "role"),
                        "police_destination" | "unit_destination"
                    )))
            && LocationKind::of(&e["values"]) == LocationKind::Unit
    });
    let location = places.next()?;
    let values = &location["values"];
    if places.next().is_some() {
        return None;
    }
    let place = place_text(values);
    if place.is_empty() {
        return None;
    }
    let place = qualified(&place, location["qualifiers"]["certainty"] == "possible");
    Some(if values["role"] == "police_origin" {
        format!("From {place}")
    } else {
        place
    })
}

fn text_field<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default().trim()
}

fn qualified(text: &str, possible: bool) -> String {
    let text = clean_english(text);
    if possible
        && !text.is_empty()
        && !["Possible", "Suspected", "Expected", "Likely"]
            .iter()
            .any(|word| text.contains(word))
    {
        format!("Possible {text}")
    } else {
        text.to_owned()
    }
}

#[derive(Clone, Copy)]
struct VerifiedReport<'a> {
    ui: &'a Value,
    confirmed: &'a Value,
}

impl<'a> VerifiedReport<'a> {
    fn new(document: &'a Value) -> Option<Self> {
        let ui = &document["ui_annotation"];
        if document["metadata_status"] != "verified_event"
            || ui["schema_version"] != 1
            || ui["ui_relevance"] != "update"
            || ui["review_status"] != "accepted"
            || ui["native_association_verified"] != true
            || !ui["issues"].as_array()?.is_empty()
            || document["confirmed"]["events"].as_array()?.is_empty()
        {
            return None;
        }
        let [review] = ui["review_refs"].as_array()?.as_slice() else {
            return None;
        };
        let [rule] = document["confirmed"]["native_rule_hashes"]
            .as_array()?
            .as_slice()
        else {
            return None;
        };
        let (source, branch) = review.as_str()?.strip_prefix("native:")?.rsplit_once(':')?;
        branch.parse::<u32>().ok()?;
        let (_, reviewed_rule) = source.rsplit_once(':')?;
        if reviewed_rule != rule.as_str()? {
            return None;
        }
        Some(Self {
            ui,
            confirmed: &document["confirmed"],
        })
    }

    fn contextual_effects(self) -> Option<&'a [Value]> {
        let effects = self.ui["contextual_effects"].as_array()?;
        (self.ui["application_scope"] == "composed_only"
            && effects.iter().all(|e| bound_value(&e["values"])))
        .then_some(effects.as_slice())
    }

    fn rule(self) -> Option<&'a str> {
        let [event] = self.confirmed["events"].as_array()?.as_slice() else {
            return None;
        };
        event["native_rule_name"].as_str()
    }

    fn suspected_incident(self) -> Option<String> {
        if self.rule()? != "dispatch: receiving new reports - could be our suspect" {
            return None;
        }
        let mut crimes = self.confirmed["parameters"]
            .as_array()?
            .iter()
            .filter(|p| p["slot_name"] == "a crime");
        let crime = crimes.next()?;
        let name = clean_english(text_field(crime, "value"));
        if crimes.next().is_some()
            || crime["value_basis"] != "verified_original_grammar_expansion"
            || name.is_empty()
        {
            return None;
        }
        Some(format!("Possible link · {name}"))
    }
}

fn bound_value(value: &Value) -> bool {
    match value {
        Value::Object(map) => !map.contains_key("slot") && map.values().all(bound_value),
        Value::Array(items) => items.iter().all(bound_value),
        Value::String(s) => s != "inherit_composed_subject",
        _ => true,
    }
}

fn suspect_fact(effect: &Value) -> bool {
    let scope = effect["qualifiers"]["subject_scope"]
        .as_str()
        .or_else(|| effect["subject"].as_str())
        .unwrap_or_default();
    !matches!(
        scope,
        "police"
            | "officer"
            | "victim"
            | "bystander"
            | "civilian"
            | "canine"
            | "speaker_officer"
            | "speaker_unit"
            | "addressed_units"
            | "addressed_police_units"
            | "unidentified_driver"
            | "all_police_units"
            | "responding_police_units"
            | "pursuit_units"
            | "ems"
            | "fire_department"
            | "emergency_response"
    ) && !scope.starts_with("police_")
        && !scope.starts_with("officer_")
        && !scope.starts_with("support_")
}

fn subject_id(values: &Value) -> &str {
    match values["subjectId"].as_str().unwrap_or_default() {
        "suspect_a" | "suspect_1" | "first" => "A",
        "suspect_b" | "suspect_2" | "second" => "B",
        "suspect_c" | "suspect_3" | "third" | "reported_third_suspect" => "C",
        "additional_unassigned"
        | "additional_unattributed"
        | "unattributed_additional"
        | "additional_suspect" => "additional",
        "" | "unassigned" | "unknown" | "one_unattributed" => "unattributed",
        "suspect" => "suspect_single",
        s if s.starts_with("unassigned_") || s.starts_with("unattributed_") => "unattributed",
        s => s,
    }
}

impl Suspect {
    fn snapshot(&self, multiple: bool) -> PoliceSuspectCard {
        let mut card = self.card.clone();
        if card.label.is_empty() || contains_cjk(&card.label) {
            card.label = match self.subject.as_str() {
                id @ ("A" | "B" | "C") => format!("Suspect {id}"),
                "additional" => "Additional suspect".into(),
                "unattributed" if multiple => "Unidentified".into(),
                _ => "Suspect".into(),
            };
        }
        if contains_cjk(&card.appearance) {
            card.appearance.clear();
        }
        if card.clothing.top.as_deref().is_some_and(contains_cjk) {
            card.clothing.top = None;
        }
        if card.clothing.bottom.as_deref().is_some_and(contains_cjk) {
            card.clothing.bottom = None;
        }
        if card.clothing.full_body.as_deref().is_some_and(contains_cjk) {
            card.clothing.full_body = None;
        }
        if card.clothing.headgear.as_deref().is_some_and(contains_cjk) {
            card.clothing.headgear = None;
        }
        card
    }

    fn sync_appearance(&mut self) {
        self.card.appearance = self
            .appearance
            .values()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" · ");
    }

    fn update_appearance(&mut self, values: &Value, clear: bool, possible: bool) {
        let mut update = |key: &str, value: &Value| {
            if clear {
                self.appearance.remove(key);
            } else if let Some(text) = value.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                if possible && self.appearance.contains_key(key) {
                    return;
                }
                self.appearance
                    .insert(key.to_owned(), qualified(text, possible));
                self.age_sec = 0.0;
            }
        };
        if let Some(attrs) = values["attributes"].as_object() {
            for (key, value) in attrs {
                update(key, &value["description"]);
            }
        }
        if let Some(key) = values["attribute"].as_str() {
            update(key, &values["description"]);
        } else if values["description"].is_string() {
            update("description", &values["description"]);
        } else if values["marking"].is_string() {
            update("marking", &values["marking"]);
        }
        if !possible && values["identityConfirmed"] == true {
            update("name", &values["name"]);
        }
        self.sync_appearance();
    }

    fn update_clothing(&mut self, values: &Value, clear: bool, possible: bool) {
        let removed = values["removedItemKey"]
            .as_str()
            .or_else(|| values["removedItem"].as_str());
        let mut apply = |part: &str, item: &Value| {
            let name = match part {
                "top" => "top",
                "bottom" => "bottom",
                "fullBody" | "full_body" | "outfit" => "fullBody",
                "headwear" | "headgear" | "hat" | "mask" => "headgear",
                _ => return,
            };
            if clear {
                if removed.is_some_and(|key| {
                    !self
                        .clothing_types
                        .get(name)
                        .is_some_and(|old| old.eq_ignore_ascii_case(key))
                }) {
                    return;
                }
                self.clothing_types.remove(name);
                update_clothing(&mut self.card.clothing, name, None, false);
            } else {
                let desc = match text_field(item, "description") {
                    "" => text_field(item, "type"),
                    s => s,
                };
                if desc.is_empty() || (possible && self.clothing_types.contains_key(name)) {
                    return;
                }
                if name == "fullBody" && item["replacement"] == true && !possible {
                    for old in ["top", "bottom"] {
                        update_clothing(&mut self.card.clothing, old, None, false);
                        self.clothing_types.remove(old);
                    }
                } else if matches!(name, "top" | "bottom")
                    && !possible
                    && item["replacement"] == true
                {
                    update_clothing(&mut self.card.clothing, "fullBody", None, false);
                    self.clothing_types.remove("fullBody");
                }
                let key = item["typeKey"]
                    .as_str()
                    .or_else(|| item["type"].as_str())
                    .unwrap_or(desc);
                self.clothing_types.insert(name, key.to_owned());
                update_clothing(&mut self.card.clothing, name, Some(item), possible);
                self.age_sec = 0.0;
            }
        };
        if let Some(items) = values["parts"].as_object() {
            for (part, item) in items {
                apply(part, item);
            }
        } else if clear {
            if let Some(names) = values["parts"].as_array() {
                for part in names.iter().filter_map(Value::as_str) {
                    apply(part, &Value::Null);
                }
            }
        }
    }
}

fn empty_suspect(card: &PoliceSuspectCard) -> bool {
    let clothing = &card.clothing;
    card.appearance.is_empty()
        && clothing.top.is_none()
        && clothing.bottom.is_none()
        && clothing.full_body.is_none()
        && clothing.headgear.is_none()
}

fn deployment_label(stage_raw: &str) -> &str {
    match stage_raw {
        "ordered" => "Ordered",
        "dispatched" => "Dispatched",
        "requested" => "Requested",
        "expected" => "Expected",
        "deploying" => "Deploying",
        "withdrawing" => "Withdrawing",
        "refueling" => "Refueling",
        "reported" => "Reported",
        "en_route" | "responding" => "En route",
        "arrived" | "on_scene" => "On scene",
        "arriving" => "Arriving",
        "returning" => "Returning",
        "authorized" => "Authorized",
        "deployed" => "Deployed",
        other => clean_english(other),
    }
}

fn update_clothing(
    clothing: &mut ClothingSnapshot,
    name: &str,
    value: Option<&Value>,
    possible: bool,
) {
    let desc = value.map(|v| {
        qualified(
            match text_field(v, "description") {
                "" => text_field(v, "type"),
                value => value,
            },
            possible,
        )
    });
    let hex = value
        .and_then(|v| v.get("colorKey"))
        .and_then(Value::as_str)
        .and_then(color_key_to_hex);
    match name {
        "top" => {
            clothing.top = desc;
            clothing.top_color_hex = hex;
        }
        "bottom" => {
            clothing.bottom = desc;
            clothing.bottom_color_hex = hex;
        }
        "fullBody" | "full_body" | "outfit" => clothing.full_body = desc,
        "headwear" | "headgear" | "hat" | "mask" => clothing.headgear = desc,
        _ => {}
    }
}

fn vehicle_color(key: &str) -> Option<&'static str> {
    Some(match key {
        "black" => "Black",
        "white" => "White",
        "grey" | "gray" => "Gray",
        "light grey" => "Light gray",
        "dark grey" => "Dark gray",
        "silver" => "Silver",
        "dark silver" => "Dark silver",
        "gold" => "Gold",
        "pink" => "Pink",
        "red" => "Red",
        "dark red" => "Dark red",
        "bright red" => "Bright red",
        "blue" => "Blue",
        "dark blue" => "Dark blue",
        "light blue" => "Light blue",
        "green" => "Green",
        "bright green" => "Bright green",
        "brown" => "Brown",
        "beige" => "Beige",
        "orange" => "Orange",
        "dark orange" => "Dark orange",
        "bright orange" => "Bright orange",
        "yellow" => "Yellow",
        "bright yellow" => "Bright yellow",
        "purple" => "Purple",
        "dark colored" => "Dark",
        "light colored" => "Light",
        "brightly colored" => "Bright",
        "multi-colored" => "Multi-colored",
        "branded" => "Branded",
        "wrapped" => "Wrapped",
        _ => return None,
    })
}

fn parse_clothing(v: &Value) -> ClothingSnapshot {
    ClothingSnapshot {
        top: v.get("top").and_then(|x| x.as_str()).map(|s| s.to_string()),
        top_color_hex: v
            .get("top_color_hex")
            .and_then(|x| x.as_u64())
            .map(|n| n as u32),
        bottom: v
            .get("bottom")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        bottom_color_hex: v
            .get("bottom_color_hex")
            .and_then(|x| x.as_u64())
            .map(|n| n as u32),
        full_body: v
            .get("full_body")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        headgear: v
            .get("headgear")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
    }
}

fn color_key_to_hex(key: &str) -> Option<u32> {
    match key.trim().to_ascii_lowercase().as_str() {
        "dark grey" | "dark colored" => Some(0x434953),
        "dark silver" => Some(0x626975),
        "heather grey" => Some(0x92969C),
        "light grey" | "light colored" => Some(0xC8CDD4),
        "dark red" => Some(0x842C35),
        "bright red" => Some(0xF63D41),
        "dark orange" => Some(0xA34818),
        "bright orange" => Some(0xFF8A25),
        "bright yellow" => Some(0xF8DA43),
        "bright green" => Some(0x67C850),
        "dark blue" => Some(0x263F70),
        "light blue" => Some(0x84BFE9),
        "black" | "dark" => Some(0x23262B),
        "white" | "cream" | "ivory" => Some(0xEAECEF),
        "gray" | "grey" | "silver" | "charcoal" => Some(0x7C8490),
        "brown" | "maroon" | "burgundy" => Some(0x7A4B2A),
        "tan" | "beige" | "khaki" | "sand" => Some(0xC2AA82),
        "red" | "crimson" => Some(0xC83A3A),
        "orange" | "coral" => Some(0xD9762C),
        "yellow" | "gold" | "mustard" => Some(0xD4B238),
        "green" | "olive" | "teal" | "lime" => Some(0x3E7D4A),
        "blue" | "navy" | "denim" | "cyan" | "turquoise" => Some(0x3B6EA5),
        "purple" | "violet" | "lavender" => Some(0x7A4FA3),
        "pink" | "magenta" => Some(0xD46A92),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn board_cfg() -> PoliceLayoutConfig {
        PoliceLayoutConfig {
            show_status_card: true,
            show_major_event_banner: true,
            ..Default::default()
        }
    }

    #[test]
    fn phase_changes_without_new_intel_neither_show_nor_extend_the_panel() {
        let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
            keep_intel_until_clear: false,
            status_idle_timeout_sec: 3.0,
            show_status_card: true,
            ..Default::default()
        });
        fsm.set_wanted_level(3);
        for phase in ["reported", "pursuit", "heat", "visual_lost"] {
            let report = json!({"effects":[{"target":"wantedPhase","values":{"state":phase}}]});
            fsm.apply_annotation(&report.to_string(), None, 0.0);
            assert!(!fsm.snapshot().visible, "{phase}");
        }
        fsm.apply_annotation(
            r#"{"suspects":[{}],"threat_tags":[" "],"deployments":[{}]}"#,
            None,
            0.0,
        );
        assert!(!fsm.snapshot().visible);
        fsm.apply_annotation(r#"{"location":"Bay"}"#, None, 0.0);
        fsm.tick(2.0);
        for report in [
            r#"{"effects":[{"target":"wantedPhase","values":{"state":"heat"}}]}"#,
            r#"{"effects":[]}"#,
            "{}",
            "invalid",
        ] {
            fsm.apply_annotation(report, None, 0.0);
        }
        fsm.tick(1.0);
        assert!(!fsm.snapshot().visible);
    }

    #[test]
    fn verified_incident_context_is_narrower_than_a_possible_sighting() {
        let mut fsm = PoliceDispatchFsm::new(board_cfg());
        fsm.set_wanted_level(1);
        let report = json!({
            "metadata_status":"verified_event",
            "confirmed":{
                "events":[{"native_rule_name":"dispatch: receiving new reports - could be our suspect"}],
                "native_rule_hashes":["abcd"],
                "parameters":[{"slot_name":"a crime","value_basis":"verified_original_grammar_expansion","value":"robbery"}]
            },
            "ui_annotation":{
                "schema_version":1,"review_status":"accepted","ui_relevance":"update",
                "native_association_verified":true,"issues":[],"review_refs":["native:test:abcd:0"],
                "effects":[{"target":"visual","values":{"state":"suspected"},"qualifiers":{"certainty":"possible"}}]
            }
        });
        fsm.apply_annotation(&report.to_string(), None, 0.0);
        assert_eq!(fsm.snapshot().visual_headline, "Possible link · robbery");
        for (path, replacement) in [
            ("/confirmed/events/0/native_rule_name", json!("unrelated")),
            ("/confirmed/parameters/0/value_basis", json!("guessed")),
            ("/confirmed/parameters/0/slot_name", json!("area")),
            (
                "/ui_annotation/review_refs",
                json!(["native:test:abcd:0", "native:test:abcd:1"]),
            ),
            ("/ui_annotation/native_association_verified", json!(false)),
        ] {
            let mut other = report.clone();
            *other.pointer_mut(path).unwrap() = replacement;
            fsm.apply_annotation(&other.to_string(), None, 0.0);
            assert_eq!(
                fsm.snapshot().visual_headline,
                "Possible sighting",
                "{path}"
            );
        }
    }

    #[test]
    fn repeated_or_weaker_reports_do_not_duplicate_tags_or_restart_alerts() {
        let mut fsm = PoliceDispatchFsm::new(board_cfg());
        fsm.set_wanted_level(2);
        fsm.apply_annotation(
            r#"{"effects":[
            {"target":"threat","values":{"label":"Dangerous"}},
            {"target":"threat","values":{"label":"武装嫌犯"}}
        ]}"#,
            None,
            0.0,
        );
        let report = r#"{"effects":[
            {"target":"threat","values":{"label":"武装嫌犯","weaponClass":"Rifle"}},
            {"target":"majorEvent","values":{"kind":"officer_injured","label":"Officer possibly injured"},
             "qualifiers":{"certainty":"possible","evidence_source":"witness"}}
        ]}"#;
        fsm.apply_annotation(report, None, 0.0);
        fsm.tick(4.0);
        fsm.apply_annotation(report, None, 0.0);
        fsm.apply_annotation(
            r#"{"effects":[
            {"target":"threat","values":{"label":"武装嫌犯"}},
            {"target":"threat","values":{"label":"可能携带武器","certainty":"suspected"}}
        ]}"#,
            None,
            0.0,
        );
        let state = fsm.snapshot();
        assert_eq!(state.threat_tags, ["Dangerous", "Rifle"]);
        assert_eq!(state.major_event.title, "Possible Officer possibly injured");
        assert_eq!(state.major_event.detail, "Caller report");
        fsm.tick(3.0);
        assert!(!fsm.snapshot().major_event.visible);
        fsm.apply_annotation(report, None, 0.0);
        assert!(fsm.snapshot().major_event.visible);
        fsm.apply_annotation(
            r#"{"effects":[
            {"target":"majorEvent","operation":"clear"},
            {"target":"threat","operation":"clear"}
        ]}"#,
            Some("Final"),
            2.0,
        );
        let state = fsm.snapshot();
        assert!(!state.major_event.visible && !state.has_dispatch_facts());
        assert!(state.caption_visible);
    }

    #[test]
    fn orders_and_possible_facts_are_distinct_from_confirmed_reports() {
        let mut fsm = PoliceDispatchFsm::new(board_cfg());
        fsm.set_wanted_level(3);
        fsm.apply_annotation(r#"{"effects":[
            {"target":"deployment","values":{"unit":"Backup","stage":"ordered"}},
            {"target":"location","values":{"role":"incident_site","place":"North Bridge"},"qualifiers":{"certainty":"possible"}},
            {"target":"majorEvent","values":{"kind":"officer_down"},"qualifiers":{"certainty":"possible"}},
            {"target":"visual","values":{"state":"confirmed"},"qualifiers":{"certainty":"possible"}}
        ]}"#,None,0.0);
        let s = fsm.snapshot();
        assert_eq!(s.deployments[0].stage_label, "Ordered");
        assert_eq!(s.major_event.title, "Possible Officer down");
        assert_eq!(
            s.location_text.as_deref(),
            Some("Possible Incident North Bridge")
        );
        assert_eq!(s.visual_headline, "Possible sighting");
        fsm.apply_annotation(
            r#"{"effects":[
            {"target":"deployment","values":{"unit":"Backup","stage":"dispatched"}},
            {"target":"clear","operation":"clear","values":{"scope":"deployment.ordered"}}
        ]}"#,
            None,
            0.0,
        );
        let s = fsm.snapshot();
        assert_eq!(s.deployments.len(), 1);
        assert_eq!(s.deployments[0].stage_label, "Dispatched");
        fsm.apply_annotation(
            r#"{"effects":[
            {"target":"clear","operation":"clear","values":{"scope":"all_police_hud"}},
            {"target":"deployment","values":{"unit":"Backup","stage":"ordered"}}
        ]}"#,
            Some("Final"),
            2.0,
        );
        let s = fsm.snapshot();
        assert!(s.caption_visible && !s.has_dispatch_facts() && !s.major_event.visible);
        fsm.apply_annotation(r#"{"clear":true}"#, Some("End"), 2.0);
        assert_eq!(fsm.snapshot().caption_source, "End");
    }

    #[test]
    fn native_wanted_levels_do_not_keep_an_empty_board_on_screen() {
        let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
            keep_intel_until_clear: false,
            fact_expire_sec: 5.0,
            status_idle_timeout_sec: 3.0,
            show_status_card: true,
            ..Default::default()
        });
        assert!(!fsm.snapshot().visible);
        for level in 1..=6 {
            fsm.set_wanted_level(level);
            let s = fsm.snapshot();
            assert!(!s.visible && s.card_alpha == 0.0);
            assert_eq!(s.wanted_level, level);
            assert_eq!(s.visual_state, PoliceVisualState::None);
            assert!(!s.caption_visible);
        }

        fsm.apply_annotation(
            r#"{"location":"Pier","visual":{"state":"lost"}}"#,
            None,
            0.0,
        );
        fsm.tick(2.0);
        fsm.apply_annotation(r#"{"mobility":"On foot"}"#, None, 0.0);
        fsm.tick(2.0);
        fsm.apply_annotation(r#"{"deployments":[{"unit_label":"Air"}]}"#, None, 0.0);
        fsm.tick(1.0);
        let s = fsm.snapshot();
        assert!(s.location_text.is_none());
        assert_eq!(s.visual_state, PoliceVisualState::None);
        assert_eq!(s.visual_age_sec, 0.0);
        assert!(s.mobility_text.is_some());
        assert!(s.visible && s.card_alpha > 0.0);
        fsm.tick(2.0);
        let s = fsm.snapshot();
        assert!(!s.visible && s.card_alpha == 0.0);
        assert!(s.mobility_text.is_none() && s.deployments.is_empty());
        fsm.apply_annotation("{}", Some("Update"), 2.0);
        assert!(fsm.snapshot().deployments.is_empty());
    }

    #[test]
    fn card_banner_and_english_captions_respect_config_and_zero_stars() {
        let mut cfg = PoliceLayoutConfig::default();
        let mut fsm = PoliceDispatchFsm::new(cfg.clone());
        fsm.set_wanted_level(2);
        fsm.apply_annotation(r#"{"major_event":{"title":"Update"}}"#, None, 0.0);
        assert!(!fsm.snapshot().visible);
        fsm.apply_annotation("{}", Some("Copy that"), 2.0);
        let s = fsm.snapshot();
        assert!(s.visible && s.caption_visible && !s.major_event.visible);
        assert_eq!(s.card_alpha, 0.0);
        assert_eq!(s.caption_source, "Copy that");
        fsm.apply_annotation("invalid", Some("Clear"), 2.0);
        let s = fsm.snapshot();
        assert_eq!(s.caption_source, "Clear");
        cfg.display = ChannelDisplayMode::Off;
        fsm.set_config(cfg);
        let s = fsm.snapshot();
        assert!(!s.visible && !s.caption_visible);
        fsm.set_wanted_level(0);
        fsm.set_config(PoliceLayoutConfig::default());
        assert!(!fsm.snapshot().visible);
        fsm.set_wanted_level(1);
        let s = fsm.snapshot();
        assert!(s.location_text.is_none() && !s.caption_visible && !s.major_event.visible);
    }

    #[test]
    fn zero_stars_clear_pursuit_once_and_allow_new_captions_only() {
        let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
            caption_trigger: PoliceCaptionTrigger::Always,
            show_status_card: true,
            show_major_event_banner: true,
            ..Default::default()
        });
        let report = r#"{"location":"Pier","major_event":{"title":"Report"}}"#;
        fsm.set_wanted_level(2);
        fsm.apply_annotation(report, Some("Old report"), 4.0);
        let s = fsm.snapshot();
        assert!(s.caption_visible && s.major_event.visible && s.location_text.is_some());
        fsm.set_wanted_level(0);
        let s = fsm.snapshot();
        assert!(!s.visible && s.caption_source.is_empty() && s.location_text.is_none());

        fsm.apply_annotation(report, Some("New report"), 3.0);
        fsm.set_wanted_level(0);
        fsm.tick(1.0);
        let s = fsm.snapshot();
        assert!(s.visible && s.caption_visible);
        assert_eq!(s.caption_source, "New report");
        assert_eq!(s.card_alpha, 0.0);
        assert!(s.location_text.is_none() && !s.major_event.visible);
        fsm.set_config(PoliceLayoutConfig {
            display: ChannelDisplayMode::Off,
            ..Default::default()
        });
        assert!(!fsm.snapshot().visible);
        fsm.set_config(PoliceLayoutConfig::default());
        fsm.set_wanted_level(0);
        fsm.tick(2.0);
        assert!(!fsm.snapshot().visible);
        fsm.set_wanted_level(1);
        let s = fsm.snapshot();
        assert!(!s.visible && !s.caption_visible && !s.major_event.visible);
        assert!(s.location_text.is_none());
    }

    #[test]
    fn structured_dispatch_updates_visual_route_and_vehicle() {
        let mut fsm = PoliceDispatchFsm::new(board_cfg());
        fsm.set_wanted_level(2);
        fsm.apply_annotation(
            r#"{"ui_annotation":{"effects":[
                {"target":"visual","operation":"set","values":{"state":"visual"}},
                {"target":"location","operation":"set","values":{"direction":"east","role":"route"}},
                {"target":"mobility","operation":"set","values":{"mode":"car","colorKey":"pink","vehicleClass":"Van"}},
                {"target":"deployment","operation":"set","values":{"unit":"6-3-2","stage":"dispatched"}}
            ]}}"#,
            None, 0.0,
        );
        let s = fsm.snapshot();
        assert_eq!(s.visual_state, PoliceVisualState::VisualConfirmed);
        assert_eq!(s.location_text.as_deref(), Some("Eastbound"));
        assert_eq!(s.mobility_text.as_deref(), Some("Driving · Pink · Van"));
        assert_eq!(s.deployments[0].stage_label, "Dispatched");
        fsm.apply_annotation(
            r#"{"effects":[
                {"target":"visual","values":{"state":"lost"}},
                {"target":"mobility","operation":"replace","values":{"mode":"unknown","model":"Sedan"}},
                {"target":"deployment","values":{"unit":"6-3-2","stage":"withdrawn"}}
            ]}"#,
            None,
            0.0,
        );
        let s = fsm.snapshot();
        assert_eq!(s.visual_state, PoliceVisualState::VisualLost);
        assert_eq!(s.mobility_text.as_deref(), Some("Sedan"));
        assert!(s.deployments.is_empty());
        fsm.apply_annotation(
            r#"{"effects":[{"target":"visual","values":{"state":"regained"}}]}"#,
            None,
            0.0,
        );
        assert_eq!(
            fsm.snapshot().visual_state,
            PoliceVisualState::VisualConfirmed
        );
    }

    #[test]
    fn only_a_verified_single_branch_can_supply_contextual_vehicle_facts() {
        let mut fsm = PoliceDispatchFsm::new(board_cfg());
        fsm.set_wanted_level(2);
        let report = serde_json::json!({
            "metadata_status": "verified_event",
            "confirmed": {"native_rule_hashes":["83cb0576"],"events":[{"event_id":390}]},
            "ui_annotation": {
                "schema_version":1, "review_status":"accepted", "ui_relevance":"update",
                "review_refs":["native:data.rpf@1ad43000:83cb0576:3"], "issues":[],
                "application_scope":"composed_only", "native_association_verified":true,
                "effects":[], "contextual_effects":[
                    {"target":"mobility","operation":"replace","values":{"mode":"vehicle","colorKey":"red"}},
                    {"target":"mobility","operation":"set","values":{"vehicleClass":"Muscle","mode":"car"}}
                ]
            }
        });
        for (path, value) in [
            ("/metadata_status", serde_json::json!("source_candidate")),
            (
                "/ui_annotation/review_refs",
                serde_json::json!(["native:data:other:3"]),
            ),
            (
                "/ui_annotation/review_refs",
                serde_json::json!(["native:data:83cb0576:3", "native:data:83cb0576:2"]),
            ),
            (
                "/ui_annotation/contextual_effects/1/values/vehicleClass",
                serde_json::json!({"slot":"class"}),
            ),
            ("/ui_annotation/issues", serde_json::json!(["unresolved"])),
        ] {
            let mut other = report.clone();
            *other.pointer_mut(path).unwrap() = value;
            fsm.apply_annotation(&other.to_string(), Some("Caption"), 1.0);
            assert!(fsm.snapshot().caption_visible);
            assert!(fsm.snapshot().mobility_text.is_none(), "{path}");
        }
        fsm.apply_annotation(&report.to_string(), None, 0.0);
        assert_eq!(
            fsm.snapshot().mobility_text.as_deref(),
            Some("Driving · Red · Muscle")
        );
    }

    #[test]
    fn people_keep_separate_descriptions_clothing_and_expiry() {
        let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
            keep_intel_until_clear: false,
            fact_expire_sec: 5.0,
            show_status_card: true,
            ..Default::default()
        });
        fsm.set_wanted_level(2);
        fsm.apply_annotation(
            r#"{"effects":[
                {"target":"appearance","values":{"subjectId":"suspect_b","attributes":{"build":{"description":"Slim"}}}},
                {"target":"appearance","values":{"subjectId":"suspect_a","attributes":{"age":{"description":"40s"}}}},
                {"target":"appearance","values":{"subjectId":"suspect_3","description":"50s"}},
                {"target":"clothing","values":{"subjectId":"A","parts":{"top":{"description":"Blue top"}}}},
                {"target":"clothing","values":{"subjectId":"suspect_b","parts":{"top":{"description":"Black top"}}}},
                {"target":"suspects","values":{"label":"Multiple suspects","state":"multiple"}}
            ]}"#,
            None, 0.0,
        );
        let people = fsm.snapshot().suspects;
        assert_eq!(people.len(), 3);
        assert_eq!(people[0].label, "Suspect A");
        assert_eq!(people[0].appearance, "40s");
        assert_eq!(people[0].clothing.top.as_deref(), Some("Blue top"));
        assert_eq!(people[1].label, "Suspect B");
        assert_eq!(people[1].appearance, "Slim");
        assert_eq!(people[1].clothing.top.as_deref(), Some("Black top"));
        assert_eq!(people[2].label, "Suspect C");
        assert_eq!(people[2].appearance, "50s");
        fsm.tick(3.0);
        fsm.apply_annotation(
            r#"{"effects":[
                {"target":"clothing","operation":"clear","values":{"subjectId":"suspect_1","parts":["top"]}},
                {"target":"appearance","values":{"subjectId":"B","attribute":"eyewear","description":"Sunglasses"}},
                {"target":"clothing","values":{"subjectId":"unassigned","parts":{"headgear":{"description":"Hat"}}}}
            ]}"#,
            None, 0.0,
        );
        let people = fsm.snapshot().suspects;
        assert_eq!(people.len(), 4);
        assert!(people[0].clothing.top.is_none());
        assert_eq!(people[1].clothing.top.as_deref(), Some("Black top"));
        assert!(people[1].appearance.contains("Sunglasses"));
        assert_eq!(people[3].label, "Unidentified");
        fsm.tick(2.1);
        let s = fsm.snapshot();
        assert!(s.suspects_count_label.is_none());
        assert_eq!(s.suspects.len(), 2);
        assert_eq!(s.suspects[0].label, "Suspect B");
        assert_eq!(s.suspects[1].clothing.headgear.as_deref(), Some("Hat"));
    }

    #[test]
    fn a_retracted_hat_does_not_erase_a_different_hat() {
        let mut fsm = PoliceDispatchFsm::new(board_cfg());
        fsm.set_wanted_level(1);
        fsm.apply_annotation(
            r#"{"effects":[
                {"target":"clothing","values":{"subjectId":"unattributed","parts":{"headgear":{"typeKey":"cap","description":"White cap"}}}},
                {"target":"clothing","operation":"clear","values":{"parts":["headgear"],"removedItemKey":"helmet"}}
            ]}"#,
            None, 0.0,
        );
        assert_eq!(fsm.snapshot().suspects.len(), 1);
        fsm.apply_annotation(
            r#"{"effects":[{"target":"clothing","operation":"clear","values":{"parts":["headgear"],"removedItemKey":"cap"}}]}"#,
            None, 0.0,
        );
        assert!(fsm.snapshot().suspects.is_empty());
    }

    #[test]
    fn candidate_retractions_do_not_undo_confirmed_reports() {
        let mut fsm = PoliceDispatchFsm::new(board_cfg());
        fsm.set_wanted_level(2);
        fsm.apply_annotation(
            r#"{"effects":[
                {"target":"visual","values":{"state":"visual"}},
                {"target":"mobility","values":{"mode":"foot"}},
                {"target":"visual","values":{"state":"suspected"}},
                {"target":"clear","operation":"clear","values":{"scope":["visual.candidate_match","mobility.candidate_vehicle_match"]}}
            ]}"#,
            None, 0.0,
        );
        let s = fsm.snapshot();
        assert_eq!(s.visual_state, PoliceVisualState::VisualConfirmed);
        assert_eq!(s.mobility_text.as_deref(), Some("On foot"));
    }

    #[test]
    fn a_unit_destination_does_not_replace_a_sighting_or_turn_a_breached_roadblock_into_a_request()
    {
        let mut fsm = PoliceDispatchFsm::new(board_cfg());
        fsm.set_wanted_level(4);
        fsm.apply_annotation(r#"{"effects":[
            {"target":"location","values":{"role":"passed_landmark","place":"Bay Pier"}},
            {"target":"deployment","values":{"unit":"Roadblock","stage":"reported","label":"Breached"}}
        ]}"#,None,0.0);
        fsm.tick(2.0);
        fsm.apply_annotation(
            r#"{"effects":[
            {"target":"location","values":{"role":"police_destination","place":"North Bridge"}},
            {"target":"deployment","values":{"unit":"Patrol","stage":"ordered"}}
        ]}"#,
            None,
            0.0,
        );
        let s = fsm.snapshot();
        assert_eq!(s.location_text.as_deref(), Some("Past Bay Pier"));
        assert_eq!(s.location_age_sec, 2.0);
        assert_eq!(s.deployments[0].stage_label, "Breached");
        assert_eq!(s.deployments[0].age_sec, 2.0);
        assert_eq!(s.deployments[1].age_sec, 0.0);
        assert_eq!(s.deployments[1].direction.as_deref(), Some("North Bridge"));
        fsm.apply_annotation(
            r#"{"effects":[{"target":"deployment","values":{"unit":"Roadblock","stage":"deploying"}}]}"#,
            None,
            0.0,
        );
        assert_eq!(fsm.snapshot().deployments[0].stage_label, "Deploying");
    }

    #[test]
    fn localizes_location_roles_and_ignores_stale_sightings() {
        let mut fsm = PoliceDispatchFsm::new(board_cfg());
        fsm.set_wanted_level(3);
        fsm.apply_annotation(
            r#"{"effects":[
            {"target":"location","values":{"role":"last_seen","place":"Riverside","direction":"west"}}
        ]}"#,
            None,
            0.0,
        );
        assert_eq!(
            fsm.snapshot().location_text.as_deref(),
            Some("Last seen Riverside · Westbound")
        );
        fsm.apply_annotation(r#"{"effects":[
            {"target":"location","values":{"role":"reported","place":"North Shore"},"qualifiers":{"time_scope":"historical"}}
        ]}"#,None,0.0);
        assert_eq!(
            fsm.snapshot().location_text.as_deref(),
            Some("Last seen Riverside · Westbound")
        );
    }

    #[test]
    fn live_dispatch_stages_have_english_labels() {
        let mut fsm = PoliceDispatchFsm::new(board_cfg());
        fsm.set_wanted_level(3);
        fsm.apply_annotation(
            r#"{"effects":[
                {"target":"wantedPhase","values":{"state":"pursuit"}},
                {"target":"mobility","values":{"mode":"swimming"}},
                {"target":"deployment","values":{"unit":"Backup","stage":"arriving"}},
                {"target":"deployment","values":{"unit":"Air","stage":"returning"}},
                {"target":"deployment","values":{"unit":"Units","stage":"authorized"}}
            ]}"#,
            None,
            0.0,
        );
        let s = fsm.snapshot();
        assert!(s.visual_headline.is_empty());
        assert_eq!(s.mobility_text.as_deref(), Some("Swimming"));
        assert_eq!(s.deployments[0].stage_label, "Arriving");
        assert_eq!(s.deployments[1].stage_label, "Returning");
        assert_eq!(s.deployments[2].stage_label, "Authorized");
    }

    #[test]
    fn cjk_free_text_from_upstream_metadata_is_omitted() {
        let mut fsm = PoliceDispatchFsm::new(board_cfg());
        fsm.set_wanted_level(2);
        fsm.apply_annotation(
            r#"{
                "visual": {"state": "confirmed", "headline": "目击确认"},
                "mobility": "驾驶黑色跑车",
                "location": "海洋大道",
                "threat_tags": ["持械", "Armed"],
                "suspects_count_label": "2 名嫌疑人",
                "suspects": [{"label": "主犯", "appearance": "高个", "clothing": {"top": "夹克", "bottom": "Jeans"}}],
                "deployments": [{"unit_label": "K9", "stage_label": "合围中", "direction": "东北"}],
                "major_event": {"title": "重型增援", "detail": "特警直升机"}
            }"#,
            Some("Suspect spotted!"),
            3.0,
        );
        let s = fsm.snapshot();
        assert!(s.visual_headline.is_empty());
        assert!(s.mobility_text.is_none());
        assert!(s.location_text.is_none());
        assert_eq!(s.threat_tags, ["Armed"]);
        assert!(s.suspects_count_label.is_none());
        assert_eq!(s.suspects[0].label, "Suspect");
        assert!(s.suspects[0].appearance.is_empty());
        assert!(s.suspects[0].clothing.top.is_none());
        assert_eq!(s.suspects[0].clothing.bottom.as_deref(), Some("Jeans"));
        assert!(s.deployments[0].stage_label.is_empty());
        assert!(s.deployments[0].direction.is_none());
        assert!(!s.major_event.visible);
        assert_eq!(s.caption_source, "Suspect spotted!");
    }

    #[test]
    fn dispatch_retractions_preserve_unrelated_facts_and_the_final_caption() {
        let mut fsm = PoliceDispatchFsm::new(board_cfg());
        fsm.set_wanted_level(2);
        fsm.apply_annotation(
            r#"{"effects":[
                {"target":"visual","values":{"state":"suspected"}},
                {"target":"location","values":{"place":"Pier"}},
                {"target":"mobility","values":{"mode":"car"}},
                {"target":"threat","values":{"label":"Dangerous"}},
                {"target":"appearance","values":{"attribute":"eyewear","description":"Sunglasses"}},
                {"target":"clothing","values":{"parts":{"top":{"description":"Blue top"}}}},
                {"target":"deployment","values":{"unit":"Backup","stage":"ordered"}},
                {"target":"deployment","values":{"unit":"1","stage":"on_scene"}},
                {"target":"majorEvent","values":{"label":"Alert"}},
                {"target":"tracker","values":{"label":"Signal acquired","active":true}}
            ]}"#,
            None,
            0.0,
        );
        let s = fsm.snapshot();
        assert_eq!(s.tracker_text.as_deref(), Some("Signal acquired"));
        assert_eq!(s.suspects[0].appearance, "Sunglasses");
        fsm.apply_annotation(
            r#"{"effects":[
                {"target":"appearance","operation":"clear","values":{"attribute":"eyewear","description":"Sunglasses"}},
                {"target":"clear","operation":"clear","values":{"scope":["threat","suspect_vehicle","visual.candidate_match"]}},
                {"target":"clear","operation":"clear","values":{"scope":["deployment.requested","deployment.ordered"],"unit":"Backup"}},
                {"target":"tracker","values":{"label":"Signal lost","active":false}}
            ]}"#,
            None, 0.0,
        );
        let s = fsm.snapshot();
        assert_eq!(s.visual_state, PoliceVisualState::None);
        assert_eq!(s.location_text.as_deref(), Some("Pier"));
        assert_eq!(s.tracker_text.as_deref(), Some("Signal lost"));
        assert!(s.threat_tags.is_empty() && s.mobility_text.is_none());
        assert!(s.suspects[0].appearance.is_empty());
        assert_eq!(s.suspects[0].clothing.top.as_deref(), Some("Blue top"));
        assert_eq!(s.deployments.len(), 1);
        assert_eq!(s.deployments[0].unit_label, "1");
        assert!(s.major_event.visible);
        fsm.apply_annotation(
            r#"{"effects":[{"target":"clear","operation":"clear","values":{"scope":"all_police_hud"}}]}"#,
            Some("Clear"), 2.0,
        );
        let s = fsm.snapshot();
        assert!(s.visible && s.card_alpha == 0.0 && s.caption_visible);
        assert!(s.location_text.is_none() && s.tracker_text.is_none() && !s.major_event.visible);
        assert!(s.suspects.is_empty() && s.deployments.is_empty());
    }

    #[test]
    fn structured_clothing_clear_removes_only_named_parts_and_their_swatches() {
        let mut fsm = PoliceDispatchFsm::new(board_cfg());
        fsm.set_wanted_level(1);
        fsm.apply_annotation(
            r#"{"effects":[{"target":"clothing","operation":"set","values":{"parts":{
                "top":{"description":"T-shirt","colorKey":"bright green"},
                "bottom":{"description":"Jeans","colorKey":"blue"},
                "headgear":{"description":"Hat"}
            }}}]}"#,
            None,
            0.0,
        );
        let swatch = fsm.snapshot().suspects[0].clothing.top_color_hex;
        assert!(swatch.is_some() && swatch != color_key_to_hex("green"));
        fsm.apply_annotation(
            r#"{"effects":[{"target":"clothing","operation":"clear","values":{"parts":["headgear","top"]}}]}"#,
            None, 0.0,
        );
        let c = &fsm.snapshot().suspects[0].clothing;
        assert!(c.top.is_none() && c.top_color_hex.is_none() && c.headgear.is_none());
        assert_eq!(c.bottom.as_deref(), Some("Jeans"));
        assert_eq!(c.bottom_color_hex, Some(0x3B6EA5));
        fsm.apply_annotation(
            r#"{"effects":[{"target":"clothing","op":"clear","values":{"parts":["bottom"]}}]}"#,
            None,
            0.0,
        );
        assert!(fsm.snapshot().suspects.is_empty());
    }

    #[test]
    fn fsm_transitions_timeouts_and_wanted_zero_clear() {
        let mut fsm = PoliceDispatchFsm::new(PoliceLayoutConfig {
            keep_intel_until_clear: false,
            show_status_card: true,
            show_major_event_banner: true,
            ..Default::default()
        });
        fsm.set_wanted_level(3);

        let ann = r#"{
            "visual": {"state": "confirmed", "headline": "Visual confirmed"},
            "mobility": "Black sports car",
            "location": "Vice Beach",
            "threat_tags": ["Armed"],
            "suspects_count_label": "2 suspects",
            "suspects": [{"label": "Primary", "appearance": "Tall", "clothing": {"top": "Jacket", "top_color_hex": 16711680}}],
            "deployments": [{"unit_label": "K9", "stage_label": "Closing", "direction": "NE", "is_urgent": true}],
            "major_event": {"title": "Heavy backup", "detail": "SWAT chopper airborne"}
        }"#;

        fsm.apply_annotation(ann, Some("Suspect spotted!"), 4.0);
        let s = fsm.snapshot();
        assert!(s.visible);
        assert_eq!(s.visual_state, PoliceVisualState::VisualConfirmed);
        assert_eq!(s.suspects[0].clothing.top_color_hex, Some(0xFF0000));
        assert!(s.major_event.visible);
        assert!(s.caption_visible);

        fsm.tick(10.0);
        assert!(!fsm.snapshot().major_event.visible); // > 6.5s
        assert!(!fsm.snapshot().caption_visible); // > 4.0s
        fsm.apply_annotation(
            r#"{"deployments":[{"unit_label":"K9","stage_label":"Arrived","is_urgent":true}]}"#,
            None,
            0.0,
        );
        assert!((fsm.snapshot().deployments[0].remaining_sec - 20.0).abs() < 0.01);

        fsm.tick(31.0);
        assert_eq!(fsm.snapshot().card_alpha, 0.0);
        assert!(fsm.snapshot().suspects.is_empty());

        // Wanted level 0 clears immediately
        fsm.apply_annotation(r#"{"location":"Downtown"}"#, None, 0.0);
        assert!(fsm.snapshot().visible);
        fsm.set_wanted_level(0);
        assert!(!fsm.snapshot().visible);
        assert_eq!(fsm.snapshot().location_text, None);
    }
}
