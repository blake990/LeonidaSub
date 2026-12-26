use crate::NpcIndex;
use anyhow::Result;
use leonida_core::{normalize_english_contractions, SubtitleCue};
use rusqlite::Connection;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;

#[derive(Debug, Clone)]
pub struct PoliceTrack {
    pub n: i64,
    pub id: String,
    pub title: String,
    pub duration_sec: f32,
    pub cues: Vec<SubtitleCue>,
    pub ui_annotation: Option<String>,
}

impl PoliceTrack {
    fn is_officer(&self) -> bool {
        let Some(meta) = self
            .ui_annotation
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
        else {
            return false;
        };
        // Installer packs retain category and event_system but omit speaker_role.
        meta["category"] == "police_radio"
            && (meta["event_system"].is_null() || meta["event_system"] == "SpeechContext")
            && meta["ui_annotation"]
                .get("speaker_role")
                .is_none_or(|role| role == "officer")
            && self
                .cues
                .iter()
                .all(|c| c.speaker.as_deref().is_none_or(|s| s.trim().is_empty()))
            && self
                .cues
                .iter()
                .any(|c| c.end_sec > c.start_sec && !c.source.trim().is_empty())
    }

    pub fn is_dispatch(&self) -> bool {
        if self.cues.iter().any(|cue| {
            matches!(
                cue.speaker.as_deref().map(str::trim),
                Some("Central/heli dispatch" | "空中警用扩音" | "机场塔台")
            )
        }) {
            return true;
        }
        let Some(value) = self
            .ui_annotation
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        else {
            return false;
        };
        value["category"] == "dispatch_central"
            || value["event_system"] == "DispatchEvent"
            || value.get("ui_annotation").unwrap_or(&value)["effects"]
                .as_array()
                .is_some_and(|effects| !effects.is_empty())
    }

    pub fn speaker_label_from_parts(is_dispatch: bool, cue_speaker: Option<&str>) -> &'static str {
        match cue_speaker.map(str::trim) {
            Some("空中警用扩音") => "Heli",
            Some("机场塔台") => "Air Traffic",
            Some("Central/heli dispatch") => "Dispatch",
            _ => {
                if is_dispatch {
                    "Dispatch"
                } else {
                    "Officer (Radio)"
                }
            }
        }
    }

    pub fn history_speaker_label(&self, cue: &SubtitleCue) -> &'static str {
        Self::speaker_label_from_parts(self.is_dispatch(), cue.speaker.as_deref())
    }
}

#[cfg(test)]
mod speaker_label_tests {
    use super::*;

    #[test]
    fn maps_police_speaker_labels_correctly() {
        let cue = |speaker: Option<&str>| SubtitleCue {
            start_sec: 0.0,
            end_sec: 1.0,
            source: "Unit 1".into(),
            speaker: speaker.map(str::to_owned),
        };
        let track = PoliceTrack {
            n: 0,
            id: "t".into(),
            title: String::new(),
            duration_sec: 1.0,
            cues: vec![],
            ui_annotation: None,
        };
        assert_eq!(track.history_speaker_label(&cue(Some("空中警用扩音"))), "Heli");
        assert_eq!(track.history_speaker_label(&cue(Some("机场塔台"))), "Air Traffic");
        assert_eq!(track.history_speaker_label(&cue(Some("Central/heli dispatch"))), "Dispatch");
        assert_eq!(track.history_speaker_label(&cue(Some(""))), "Officer (Radio)");
        assert_eq!(
            PoliceTrack::speaker_label_from_parts(true, None),
            "Dispatch"
        );
    }
}

struct Variant {
    id: Box<str>,
    duration_ms: u32,
}

impl Variant {
    fn new(id: String) -> Self {
        Self {
            id: id.into_boxed_str(),
            duration_ms: 0,
        }
    }
}

const DURATION_MATCH_TOLERANCE_MS: u32 = 150;
const SAMPLE_ROUNDING_MS: u32 = 1;
const SOURCE_CACHE_CAP: usize = 2048;

struct LookupWorker {
    thread: Option<JoinHandle<()>>,
}

impl Drop for LookupWorker {
    fn drop(&mut self) {
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Default)]
struct SharedPoliceCache {
    entries: FxHashMap<String, Option<PoliceTrack>>,
    order: std::collections::VecDeque<String>,
    in_flight: FxHashSet<String>,
}

impl SharedPoliceCache {
    fn get(&self, key: &str) -> Option<&Option<PoliceTrack>> {
        self.entries.get(key)
    }

    fn insert(&mut self, key: String, value: Option<PoliceTrack>) {
        self.in_flight.remove(&key);
        if let std::collections::hash_map::Entry::Occupied(mut e) = self.entries.entry(key.clone())
        {
            e.insert(value);
            return;
        }
        if self.entries.len() >= SOURCE_CACHE_CAP {
            let evict = SOURCE_CACHE_CAP / 2;
            for _ in 0..evict {
                if let Some(old) = self.order.pop_front() {
                    self.entries.remove(&old);
                } else {
                    break;
                }
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, value);
    }
}

#[derive(Default)]
pub struct PoliceIndex {
    pub loaded: bool,
    pub tracks: Vec<PoliceTrack>,
    pub cue_count: usize,
    pub indexed_sources: usize,
    pub by_audio_id: FxHashMap<String, usize>,
    pub by_bank_hash: FxHashMap<u32, usize>,
    pub by_stream_id: FxHashMap<u32, usize>,
    pub by_wave_hash: FxHashMap<u32, usize>,
    /// Compact on-demand index for the 1.1M-row production police DB: `wave_hash(u32) -> bank(u64)`.
    /// Reconstructs `audio_<bank:x>_<wave:08x>` in O(1) without holding 3 GB of SQLite rows in RAM.
    wave_to_bank: FxHashMap<u32, u64>,
    alternate_sources: FxHashMap<u32, Vec<Variant>>,
    legacy_collisions: FxHashSet<u32>,
    sub_conn: Option<Mutex<Connection>>,
    meta_conn: Option<Mutex<Connection>>,
    source_cache: Arc<Mutex<SharedPoliceCache>>,
    worker_tx: Option<mpsc::Sender<String>>,
    _worker: Option<LookupWorker>,
}

fn query_source_from_conns(
    sub_conn: Option<&Connection>,
    meta_conn: Option<&Connection>,
    audio_id: &str,
) -> Option<PoliceTrack> {
    let mut cues = Vec::new();
    let mut max_end: f32 = 0.0;

    if let Some(conn) = sub_conn {
        if let Ok(mut stmt) = conn.prepare_cached(
            "SELECT a, b, COALESCE(src, ''), speaker FROM subtitle_cue WHERE audio_id = ?1 ORDER BY a",
        ) {
            if let Ok(mut rows) = stmt.query([audio_id]) {
                while let Ok(Some(row)) = rows.next() {
                    if let (Ok(a), Ok(b), Ok(src), Ok(speaker)) = (
                        row.get::<_, f64>(0),
                        row.get::<_, f64>(1),
                        row.get::<_, String>(2),
                        row.get::<_, Option<String>>(3),
                    ) {
                        if src.trim().is_empty() {
                            continue;
                        }
                        let end_f = b as f32;
                        if end_f > max_end {
                            max_end = end_f;
                        }
                        cues.push(SubtitleCue {
                            start_sec: a as f32,
                            end_sec: end_f,
                            source: normalize_english_contractions(&src).into_owned(),
                            speaker,
                        });
                    }
                }
            }
        }
    }

    let mut ui_annotation = None;
    if let Some(conn) = meta_conn {
        if let Ok(mut stmt) = conn
            .prepare_cached("SELECT metadata_json FROM audio_metadata WHERE asset_id = ?1 LIMIT 1")
        {
            if let Ok(mj) = stmt.query_row([audio_id], |r| r.get::<_, String>(0)) {
                ui_annotation = Some(mj);
            }
        }
    }

    if cues.is_empty() && ui_annotation.is_none() {
        None
    } else {
        Some(PoliceTrack {
            n: 0,
            title: audio_id.to_owned(),
            id: audio_id.to_owned(),
            duration_sec: max_end,
            cues,
            ui_annotation,
        })
    }
}

fn spawn_lookup_worker(
    sub_path: PathBuf,
    meta_path: Option<PathBuf>,
    cache: Arc<Mutex<SharedPoliceCache>>,
) -> Option<(mpsc::Sender<String>, LookupWorker)> {
    let (tx, rx) = mpsc::channel::<String>();
    let thread = std::thread::Builder::new()
        .name("leonida-police-db".into())
        .spawn(move || {
            let sub_conn = open_ro(&sub_path).ok();
            let meta_conn = meta_path.as_deref().and_then(|p| open_ro(p).ok());
            while let Ok(audio_id) = rx.recv() {
                let found =
                    query_source_from_conns(sub_conn.as_ref(), meta_conn.as_ref(), &audio_id);
                if let Ok(mut guard) = cache.lock() {
                    guard.insert(audio_id, found);
                }
            }
        })
        .ok()?;
    Some((
        tx,
        LookupWorker {
            thread: Some(thread),
        },
    ))
}

impl std::fmt::Debug for PoliceIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PoliceIndex")
            .field("loaded", &self.loaded)
            .field("tracks", &self.tracks.len())
            .field("indexed_sources", &self.indexed_sources)
            .field("wave_to_bank", &self.wave_to_bank.len())
            .finish()
    }
}

impl PoliceIndex {
    pub fn track_count(&self) -> usize {
        self.indexed_sources.max(self.tracks.len())
    }

    pub fn load(police_dir: &Path, lang: &str) -> Result<Self> {
        if !police_dir.is_dir() {
            return Ok(Self::default());
        }

        let sub_path = police_dir.join(format!("unified.subtitles.{lang}.sqlite"));
        let meta_path = police_dir.join("police-metadata.sqlite");

        // Fast production path: 1.1M-row unified police DB with `subtitle_sources` + indexed B-trees.
        if sub_path.is_file() {
            if let Ok(sub_conn) = open_ro(&sub_path) {
                if sub_conn
                    .prepare("SELECT canonical_source_id FROM subtitle_sources LIMIT 1")
                    .is_ok()
                {
                    let mut wave_to_bank: FxHashMap<u32, u64> = FxHashMap::default();
                    wave_to_bank.reserve(1_120_000);
                    let mut alternate_sources: FxHashMap<u32, Vec<Variant>> = FxHashMap::default();
                    let mut indexed_sources = 0usize;

                    {
                        let mut stmt =
                            sub_conn.prepare("SELECT canonical_source_id FROM subtitle_sources")?;
                        let mut rows = stmt.query([])?;
                        while let Some(row) = rows.next()? {
                            if let Ok(aid) = row.get::<_, String>(0) {
                                if let Some((bank, wave)) = parse_audio_bank_wave(&aid) {
                                    indexed_sources += 1;
                                    if let std::collections::hash_map::Entry::Vacant(slot) =
                                        wave_to_bank.entry(wave)
                                    {
                                        slot.insert(bank);
                                    } else {
                                        alternate_sources
                                            .entry(wave)
                                            .or_default()
                                            .push(Variant::new(aid));
                                    }
                                } else if let Some(wave) = variant_stream(&aid) {
                                    indexed_sources += 1;
                                    alternate_sources
                                        .entry(wave)
                                        .or_default()
                                        .push(Variant::new(aid));
                                }
                            }
                        }
                    }

                    for (&wave, variants) in &mut alternate_sources {
                        if let Some(bank) = wave_to_bank.remove(&wave) {
                            variants.push(Variant::new(format!("audio_{bank:x}_{wave:08x}")));
                        }
                    }
                    index_variant_durations(&sub_conn, &mut alternate_sources)?;

                    let meta_conn = if meta_path.is_file() {
                        open_ro(&meta_path).ok().map(Mutex::new)
                    } else {
                        None
                    };
                    let source_cache = Arc::new(Mutex::new(SharedPoliceCache::default()));
                    let worker = spawn_lookup_worker(
                        sub_path.clone(),
                        meta_path.is_file().then(|| meta_path.clone()),
                        Arc::clone(&source_cache),
                    );
                    let (worker_tx, _worker) = match worker {
                        Some((tx, w)) => (Some(tx), Some(w)),
                        None => (None, None),
                    };

                    return Ok(Self {
                        loaded: indexed_sources > 0,
                        indexed_sources,
                        cue_count: indexed_sources,
                        wave_to_bank,
                        alternate_sources,
                        sub_conn: Some(Mutex::new(sub_conn)),
                        meta_conn,
                        source_cache,
                        worker_tx,
                        _worker,
                        ..Default::default()
                    });
                }
            }
        }

        let Some(conn) = legacy_catalog(police_dir) else {
            return Ok(Self::default());
        };
        let mut cues_by_audio: FxHashMap<String, Vec<SubtitleCue>> = FxHashMap::default();
        let mut cue_count = 0usize;

        if sub_path.is_file() {
            if let Ok(sub_conn) = open_ro(&sub_path) {
                if let Ok(mut stmt) = sub_conn.prepare_cached(
                    "SELECT audio_id, a, b, COALESCE(src, ''), speaker FROM subtitle_cue ORDER BY audio_id, a",
                ) {
                    if let Ok(mut rows) = stmt.query([]) {
                        while let Ok(Some(row)) = rows.next() {
                            if let (Ok(audio_id), Ok(a), Ok(b), Ok(src), Ok(speaker)) = (
                                row.get::<_, String>(0),
                                row.get::<_, f64>(1),
                                row.get::<_, f64>(2),
                                row.get::<_, String>(3),
                                row.get::<_, Option<String>>(4),
                            ) {
                                if src.trim().is_empty() {
                                    continue;
                                }
                                cues_by_audio.entry(audio_id).or_default().push(SubtitleCue {
                                    start_sec: a as f32,
                                    end_sec: b as f32,
                                    source: normalize_english_contractions(&src).into_owned(),
                                    speaker,
                                });
                                cue_count += 1;
                            }
                        }
                    }
                }
            }
        }

        let metadata = meta_path
            .is_file()
            .then(|| open_ro(&meta_path).ok())
            .flatten();
        let mut annotation = metadata.as_ref().and_then(|db| {
            [
                "SELECT metadata_json FROM audio_metadata WHERE asset_id=?1",
                "SELECT ui_annotation FROM police_metadata WHERE audio_id=?1",
                "SELECT ui_annotation FROM metadata WHERE audio_id=?1",
            ]
            .into_iter()
            .find_map(|sql| db.prepare(sql).ok())
        });
        let mut index = Self {
            cue_count,
            ..Default::default()
        };

        let has_info = conn.prepare("SELECT info FROM tracks LIMIT 1").is_ok();
        let sql = if has_info {
            "SELECT n, id, COALESCE(title, ''), COALESCE(duration, 0.0), info FROM tracks"
        } else {
            "SELECT n, id, COALESCE(title, ''), COALESCE(duration, 0.0), NULL FROM tracks"
        };

        if let Ok(mut stmt) = conn.prepare_cached(sql) {
            if let Ok(mut rows) = stmt.query([]) {
                while let Ok(Some(row)) = rows.next() {
                    let n: i64 = row.get(0)?;
                    let id: String = row.get(1)?;
                    let title: String = row.get(2)?;
                    let duration_sec = row.get::<_, f64>(3)? as f32;
                    let info_str: Option<String> = row.get(4)?;
                    let idx = index.tracks.len();

                    if let Some(ref s) = info_str {
                        if let Ok(v) = serde_json::from_str::<Value>(s) {
                            if let Some(bh) = v
                                .get("bank")
                                .and_then(|x| x.as_str())
                                .and_then(crate::parse_hex_u32)
                            {
                                index.by_bank_hash.entry(bh).or_insert(idx);
                            }
                            if let Some(sid) = v
                                .get("stream_id")
                                .and_then(|x| x.as_str())
                                .and_then(crate::parse_hex_u32)
                            {
                                if *index.by_stream_id.entry(sid).or_insert(idx) != idx {
                                    index.legacy_collisions.insert(sid);
                                }
                            }
                            if let Some(wh) = v
                                .get("wave_hash")
                                .and_then(|x| x.as_str())
                                .and_then(crate::parse_hex_u32)
                            {
                                if *index.by_wave_hash.entry(wh).or_insert(idx) != idx {
                                    index.legacy_collisions.insert(wh);
                                }
                            }
                        }
                    }

                    index.by_audio_id.entry(id.clone()).or_insert(idx);
                    let cues = cues_by_audio.remove(&id).unwrap_or_default();
                    let ui_annotation = annotation
                        .as_mut()
                        .and_then(|stmt| stmt.query_row([&id], |row| row.get(0)).ok());
                    index.tracks.push(PoliceTrack {
                        n,
                        id,
                        title,
                        duration_sec,
                        cues,
                        ui_annotation,
                    });
                }
            }
        }

        index.indexed_sources = index.tracks.len();
        index.loaded = !index.tracks.is_empty();
        Ok(index)
    }

    pub fn lookup_any_u32(&self, val: u32) -> Option<(&'static str, &PoliceTrack)> {
        if let Some(&idx) = self.by_wave_hash.get(&val) {
            return Some(("wave_hash", &self.tracks[idx]));
        }
        if let Some(&idx) = self.by_stream_id.get(&val) {
            return Some(("stream_id", &self.tracks[idx]));
        }
        if let Some(&idx) = self.by_bank_hash.get(&val) {
            return Some(("bank_hash", &self.tracks[idx]));
        }
        None
    }

    /// Diagnostic lookup, including legacy bank identifiers.
    pub fn resolve_u32(&self, val: u32) -> Option<(&'static str, PoliceTrack)> {
        if let Some((kind, tr)) = self.lookup_any_u32(val) {
            return Some((kind, tr.clone()));
        }
        let kind =
            if self.wave_to_bank.contains_key(&val) || self.alternate_sources.contains_key(&val) {
                "wave_hash"
            } else {
                "stream_id"
            };
        Some((kind, self.resolve_dispatch(val, None)?))
    }

    /// The upper three bits of a runtime wave are absent from the audio archive stream ID.
    /// Colliding streams need an independent match on the playing sound's duration.
    /// Non-blocking dispatch lookup for GTA VI's script thread: returns immediately on cache hit,
    /// or enqueues a background SQLite lookup and returns `None` until ready on a subsequent tick.
    pub fn resolve_dispatch_nonblocking(
        &self,
        wave: u32,
        duration_ms: Option<u32>,
    ) -> Option<PoliceTrack> {
        self.resolve_dispatch_inner(wave, duration_ms, true)
    }

    pub fn resolve_dispatch(&self, wave: u32, duration_ms: Option<u32>) -> Option<PoliceTrack> {
        self.resolve_dispatch_inner(wave, duration_ms, false)
    }

    fn resolve_dispatch_inner(
        &self,
        wave: u32,
        duration_ms: Option<u32>,
        nonblocking: bool,
    ) -> Option<PoliceTrack> {
        if wave == 0 || wave == u32::MAX {
            return None;
        }
        let stream = wave & 0x1FFF_FFFF;
        for key in [wave, stream] {
            if let Some(&index) = self
                .by_wave_hash
                .get(&key)
                .or_else(|| self.by_stream_id.get(&key))
            {
                return self.tracks.get(index).cloned();
            }
        }
        let key = if self.wave_to_bank.contains_key(&wave)
            || self.alternate_sources.contains_key(&wave)
        {
            wave
        } else {
            stream
        };
        if let Some(bank) = self.wave_to_bank.get(&key) {
            let id = format!("audio_{bank:x}_{key:08x}");
            return if nonblocking {
                self.try_load_source_async(id)
            } else {
                self.load_source(id)
            };
        }
        let variants = self.alternate_sources.get(&key)?;
        if let [single] = variants.as_slice() {
            let id = single.id.to_string();
            return if nonblocking {
                self.try_load_source_async(id)
            } else {
                self.load_source(id)
            };
        }
        let expected = duration_ms.filter(|&ms| ms > 0)?;
        let unique = select_variant_by_duration(variants, expected)?;
        let id = unique.id.to_string();
        if nonblocking {
            self.try_load_source_async(id)
        } else {
            self.load_source(id)
        }
    }

    /// Nearby speech only. An ambiguous NPC match must not turn into a police caption.
    pub fn resolve_officer(
        &self,
        npc: &NpcIndex,
        container: u32,
        voices: [u32; 2],
        wave: u32,
        duration_ms: Option<u32>,
    ) -> Option<PoliceTrack> {
        self.resolve_officer_inner(npc, container, voices, wave, duration_ms, false)
    }

    /// Non-blocking variant of `resolve_officer` for the script thread.
    pub fn resolve_officer_nonblocking(
        &self,
        npc: &NpcIndex,
        container: u32,
        voices: [u32; 2],
        wave: u32,
        duration_ms: Option<u32>,
    ) -> Option<PoliceTrack> {
        self.resolve_officer_inner(npc, container, voices, wave, duration_ms, true)
    }

    fn resolve_officer_inner(
        &self,
        npc: &NpcIndex,
        container: u32,
        voices: [u32; 2],
        wave: u32,
        duration_ms: Option<u32>,
        nonblocking: bool,
    ) -> Option<PoliceTrack> {
        let expected = duration_ms.filter(|&ms| ms != 0 && ms != u32::MAX)?;
        if npc.by_stream_id.contains_key(&(wave & 0x1fff_ffff))
            || npc.by_name_joaat.contains_key(&wave)
        {
            return None;
        }
        let bank = npc.speech_bank(container, voices).ok()?;
        let track = self.resolve_recording(wave, Some(expected), bank, nonblocking)?;
        if npc.by_audio_id.contains_key(&track.id) || !track.is_officer() {
            return None;
        }
        if bank.is_none() && track_ms(&track).abs_diff(expected) > SAMPLE_ROUNDING_MS {
            return None;
        }
        Some(track)
    }

    pub fn resolve_one_shot(
        &self,
        npc: &NpcIndex,
        container: u32,
        voices: [u32; 2],
        wave: u32,
        duration_ms: Option<u32>,
    ) -> Option<PoliceTrack> {
        let bank = npc.speech_bank(container, voices).ok()?;
        self.resolve_recording(
            wave,
            duration_ms.filter(|&ms| ms != 0 && ms != u32::MAX),
            bank,
            false,
        )
    }

    /// Non-blocking variant of `resolve_one_shot` for the script thread.
    pub fn resolve_one_shot_nonblocking(
        &self,
        npc: &NpcIndex,
        container: u32,
        voices: [u32; 2],
        wave: u32,
        duration_ms: Option<u32>,
    ) -> Option<PoliceTrack> {
        let bank = npc.speech_bank(container, voices).ok()?;
        self.resolve_recording(
            wave,
            duration_ms.filter(|&ms| ms != 0 && ms != u32::MAX),
            bank,
            true,
        )
    }

    /// Returns whether a background lookup for `audio_id` is currently queued/running.
    pub fn is_lookup_pending(&self, audio_id: &str) -> bool {
        self.source_cache
            .lock()
            .is_ok_and(|c| c.in_flight.contains(audio_id))
    }

    /// Returns whether any background police database lookup is currently queued/running.
    pub fn has_pending_lookups(&self) -> bool {
        self.source_cache
            .lock()
            .is_ok_and(|c| !c.in_flight.is_empty())
    }

    fn resolve_recording(
        &self,
        wave: u32,
        duration_ms: Option<u32>,
        bank: Option<u64>,
        nonblocking: bool,
    ) -> Option<PoliceTrack> {
        let stream = wave & 0x1fff_ffff;
        if stream == 0 || wave == u32::MAX {
            return None;
        }
        if let Some(variants) = self.alternate_sources.get(&stream).filter(|v| v.len() > 1) {
            let expected = duration_ms?;
            let mut selected = None;
            for candidate in variants {
                if bank.is_some_and(|b| source_bank(&candidate.id) != Some(b)) {
                    continue;
                }
                // An unmeasured sibling or a second plausible length makes the choice unsafe.
                if candidate.duration_ms == 0 {
                    return None;
                }
                if candidate.duration_ms.abs_diff(expected) <= DURATION_MATCH_TOLERANCE_MS
                    && selected.replace(candidate).is_some()
                {
                    return None;
                }
            }
            let winner = selected?;
            if bank.is_none() && winner.duration_ms.abs_diff(expected) > SAMPLE_ROUNDING_MS {
                return None;
            }
            let id = winner.id.to_string();
            return if nonblocking {
                self.try_load_source_async(id)
            } else {
                self.load_source(id)
            };
        }
        let track = if self.tracks.is_empty() {
            self.resolve_dispatch_inner(stream, None, nonblocking)?
        } else {
            let mut selected = None;
            for key in [wave, stream] {
                if self.legacy_collisions.contains(&key) {
                    return None;
                }
                for id in [self.by_wave_hash.get(&key), self.by_stream_id.get(&key)]
                    .into_iter()
                    .flatten()
                {
                    if selected.replace(id).is_some_and(|prev| prev != id) {
                        return None;
                    }
                }
            }
            self.tracks.get(*selected?)?.clone()
        };
        let actual = track_ms(&track);
        if bank.is_some_and(|b| source_bank(&track.id) != Some(b))
            || duration_ms
                .is_some_and(|ms| actual == 0 || actual.abs_diff(ms) > DURATION_MATCH_TOLERANCE_MS)
        {
            return None;
        }
        Some(track)
    }

    fn try_load_source_async(&self, audio_id: String) -> Option<PoliceTrack> {
        if let Ok(mut cache) = self.source_cache.lock() {
            if let Some(cached) = cache.get(&audio_id) {
                return cached.clone();
            }
            if let Some(ref tx) = self.worker_tx {
                if cache.in_flight.insert(audio_id.clone()) {
                    let _ = tx.send(audio_id);
                }
                return None;
            }
        }
        self.load_source(audio_id)
    }

    fn load_source(&self, audio_id: String) -> Option<PoliceTrack> {
        if let Ok(cache) = self.source_cache.lock() {
            if let Some(cached) = cache.get(&audio_id) {
                return cached.clone();
            }
        }
        let sub_guard = self.sub_conn.as_ref().and_then(|m| m.lock().ok());
        let meta_guard = self.meta_conn.as_ref().and_then(|m| m.lock().ok());
        let result =
            query_source_from_conns(sub_guard.as_deref(), meta_guard.as_deref(), &audio_id);
        drop(sub_guard);
        drop(meta_guard);
        if let Ok(mut cache) = self.source_cache.lock() {
            cache.insert(audio_id, result.clone());
        }
        result
    }
}

fn source_bank(id: &str) -> Option<u64> {
    let base = id.split_once("_s").map_or(id, |(base, _)| base);
    parse_audio_bank_wave(base).map(|(bank, _)| bank)
}

fn track_ms(track: &PoliceTrack) -> u32 {
    (track.duration_sec * 1000.0).round() as u32
}

fn select_variant_by_duration(variants: &[Variant], expected: u32) -> Option<&Variant> {
    let mut best: Option<(u32, &Variant)> = None;
    let mut tied = false;
    for variant in variants {
        if variant.duration_ms == 0 {
            continue;
        }
        let diff = variant.duration_ms.abs_diff(expected);
        if diff > DURATION_MATCH_TOLERANCE_MS {
            continue;
        }
        match best {
            None => {
                best = Some((diff, variant));
                tied = false;
            }
            Some((best_diff, _)) if diff < best_diff => {
                best = Some((diff, variant));
                tied = false;
            }
            Some((best_diff, _)) if diff == best_diff => {
                tied = true;
            }
            _ => {}
        }
    }
    (!tied).then(|| best.map(|(_, v)| v)).flatten()
}

fn index_variant_durations(
    conn: &Connection,
    variants: &mut FxHashMap<u32, Vec<Variant>>,
) -> Result<()> {
    if variants.is_empty()
        || conn
            .prepare("SELECT audio_id, b FROM subtitle_cue LIMIT 0")
            .is_err()
    {
        return Ok(());
    }
    let indexed: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_index_list('subtitle_cue') i, pragma_index_info(i.name) c
            WHERE i.partial=0 AND c.seqno=0 AND c.name='audio_id')",
        [],
        |row| row.get(0),
    )?;
    if !indexed {
        let mut query = conn.prepare("SELECT audio_id, b FROM subtitle_cue")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let Ok(id) = row.get_ref(0)?.as_str() else {
                continue;
            };
            let wave = parse_audio_bank_wave(id)
                .map(|(_, wave)| wave)
                .or_else(|| variant_stream(id));
            let Some(shared) = wave.and_then(|w| variants.get_mut(&w)) else {
                continue;
            };
            if let Some(variant) = shared.iter_mut().find(|v| v.id.as_ref() == id) {
                let duration = row.get::<_, f32>(1).unwrap_or_default();
                variant.duration_ms = variant.duration_ms.max((duration * 1000.0).round() as u32);
            }
        }
        return Ok(());
    }
    // Read in B-tree order on the loader thread. The script thread only fetches the winning row.
    let mut shared: Vec<_> = variants
        .values_mut()
        .filter(|v| v.len() > 1)
        .flatten()
        .collect();
    shared.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    let tx = conn.unchecked_transaction()?;
    {
        let mut query = tx.prepare("SELECT MAX(b) FROM subtitle_cue WHERE audio_id = ?1")?;
        for variant in shared {
            let end: Option<f32> =
                query.query_row([variant.id.as_ref()], |row| Ok(row.get(0).ok()))?;
            variant.duration_ms = (end.unwrap_or_default() * 1000.0).round() as u32;
        }
    }
    tx.commit()?;
    Ok(())
}

// Modern catalogs hold aliases, not the standalone row IDs required by legacy packs.
pub(super) fn legacy_catalog(dir: &Path) -> Option<Connection> {
    let path = dir.join("unified.tracks.sqlite");
    if !path.is_file() {
        return None;
    }
    let db = open_ro(&path).ok()?;
    if db
        .prepare("SELECT * FROM reference_sources LIMIT 0")
        .is_ok()
    {
        return None;
    }
    db.prepare("SELECT n,id,title,duration FROM tracks LIMIT 0")
        .ok()?;
    Some(db)
}

fn open_ro(path: &Path) -> Result<Connection> {
    crate::open_immutable_ro(path)
}

#[inline]
fn parse_audio_bank_wave(aid: &str) -> Option<(u64, u32)> {
    let rest = aid.strip_prefix("audio_")?;
    let (bank_str, wave_str) = rest.rsplit_once('_')?;
    if wave_str.len() != 8 {
        return None;
    }
    let bank = u64::from_str_radix(bank_str, 16).ok()?;
    let wave = u32::from_str_radix(wave_str, 16).ok()?;
    Some((bank, wave))
}

fn variant_stream(aid: &str) -> Option<u32> {
    let (base, suffix) = aid.rsplit_once("_s")?;
    suffix.parse::<u32>().ok()?;
    parse_audio_bank_wave(base).map(|(_, wave)| wave)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variant_duration_matching_allows_tolerance_and_rejects_ties() {
        let variants = vec![
            Variant {
                id: "audio_a_00000001".into(),
                duration_ms: 1500,
            },
            Variant {
                id: "audio_b_00000001".into(),
                duration_ms: 1800,
            },
        ];
        assert_eq!(
            select_variant_by_duration(&variants, 1580).map(|v| v.id.as_ref()),
            Some("audio_a_00000001")
        );
        assert!(select_variant_by_duration(&variants, 1650).is_none());
        assert!(select_variant_by_duration(&variants, 2100).is_none());
    }

    #[test]
    fn load_source_returns_cached_track_without_db_connection() {
        let index = PoliceIndex::default();
        let track = PoliceTrack {
            n: 0,
            id: "audio_1_00000002".into(),
            title: "audio_1_00000002".into(),
            duration_sec: 1.5,
            cues: vec![SubtitleCue {
                start_sec: 0.0,
                end_sec: 1.5,
                source: "Copy that.".into(),
                speaker: None,
            }],
            ui_annotation: None,
        };
        index
            .source_cache
            .lock()
            .unwrap()
            .insert(track.id.clone(), Some(track.clone()));
        let loaded = index.load_source(track.id.clone()).expect("cached hit");
        assert_eq!(loaded.id, track.id);
        assert_eq!(loaded.cues.len(), 1);
    }
}
