#![allow(non_snake_case)]
//! LeonidaSub ASI entry point. ViceHook owns the subtitle state and a dedicated DComp host draws it.

mod anchors;
mod controller;
mod history_io;
mod input;
mod lifetime;
mod loader;
mod probe;
mod window;

use crate::anchors::ResolvedAnchors;
use crate::history_io::{copy_to_clipboard_utf16, DialogueFileLogger};
use crate::input::on_keyboard;
use crate::lifetime::{retain_module, PauseWatch};
use crate::loader::Loader;
use crate::probe::LiveProbeEngine;
use crate::window::{find_game_window, resolve_module_dir};
use leonida_core::config::{ConfigWatcher, LeonidaConfig};
use leonida_core::controls::Action;
use leonida_core::history::{DialogueHistory, HistoryAction};
use leonida_core::panel::{ControllerButton, Event, Settings};
use leonida_core::snapshot::HudSnapshot;
use leonida_render::{emergency_hide_overlay_hwnd, OverlayHost, OverlayHostOptions};
use leonida_vicehook::abi::ViceHook;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, BOOL, HANDLE, HMODULE, HWND, WAIT_OBJECT_0};
use windows::Win32::System::LibraryLoader::DisableThreadLibraryCalls;
use windows::Win32::System::Threading::{
    CreateSemaphoreW, GetCurrentProcessId, ReleaseSemaphore, SetEvent, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

const DLL_PROCESS_ATTACH: u32 = 1;
const DLL_PROCESS_DETACH: u32 = 0;

static ASI_MODULE_RAW: AtomicUsize = AtomicUsize::new(0);
static SINGLETON_SEM_RAW: AtomicUsize = AtomicUsize::new(0);
static IS_PRIMARY_INSTANCE: AtomicBool = AtomicBool::new(false);
static SHUTDOWN_FLAG: AtomicBool = AtomicBool::new(false);
static HIDE_ON_INTERRUPT: AtomicBool = AtomicBool::new(false);
static OVERLAY_HWND_RAW: AtomicUsize = AtomicUsize::new(0);
static OVERLAY_WAKE_RAW: AtomicUsize = AtomicUsize::new(0);
static OVERLAY_PAUSED: parking_lot::Mutex<Option<Arc<AtomicBool>>> = parking_lot::Mutex::new(None);

pub(crate) fn signal_overlay_interrupt() {
    let raw = OVERLAY_WAKE_RAW.load(Ordering::Acquire);
    if raw != 0 {
        unsafe {
            let _ = SetEvent(HANDLE(raw as *mut _));
        }
    }
}

pub(crate) fn signal_overlay_paused() {
    if let Some(flag) = OVERLAY_PAUSED.lock().as_ref() {
        flag.store(true, Ordering::Release);
    }
    signal_overlay_interrupt();
}

pub(crate) fn clear_overlay_handles() {
    OVERLAY_HWND_RAW.store(0, Ordering::Release);
    OVERLAY_WAKE_RAW.store(0, Ordering::Release);
    *OVERLAY_PAUSED.lock() = None;
}

/// Acquire a process-wide named Win32 semaphore (`Local\LeonidaSub_Singleton_<pid>`) so that
/// if ViceHook or dual ASI loaders load two copies of `LeonidaSub.asi` into the same game process,
/// the duplicate copy cleanly idles instead of competing for the overlay HWND or log file.
/// Unlike a mutex, a Win32 semaphore can be released safely from any thread during `DLL_PROCESS_DETACH`.
fn acquire_process_singleton() -> bool {
    let pid = unsafe { GetCurrentProcessId() };
    let name: Vec<u16> = format!("Local\\LeonidaSub_Singleton_{pid}\0")
        .encode_utf16()
        .collect();
    let Ok(sem) = (unsafe { CreateSemaphoreW(None, 1, 1, PCWSTR(name.as_ptr())) }) else {
        IS_PRIMARY_INSTANCE.store(true, Ordering::Release);
        return true;
    };
    let wait = unsafe { WaitForSingleObject(sem, 0) };
    if wait == WAIT_OBJECT_0 {
        SINGLETON_SEM_RAW.store(sem.0 as usize, Ordering::SeqCst);
        IS_PRIMARY_INSTANCE.store(true, Ordering::SeqCst);
        true
    } else {
        unsafe {
            let _ = CloseHandle(sem);
        }
        false
    }
}

fn release_process_singleton() {
    IS_PRIMARY_INSTANCE.store(false, Ordering::SeqCst);
    let raw = SINGLETON_SEM_RAW.swap(0, Ordering::SeqCst);
    if raw != 0 {
        let sem = HANDLE(raw as *mut _);
        unsafe {
            let _ = ReleaseSemaphore(sem, 1, None);
            let _ = CloseHandle(sem);
        }
    }
}

fn startup_line(hook: u32, game: u32, layer: &str, (resolved, total): (usize, usize)) -> String {
    format!(
        concat!(
            "ViceHook: hook=0x{:X} game=0x{:X} layer={} anchors={}/{} LeonidaSub=",
            env!("CARGO_PKG_VERSION")
        ),
        hook, game, layer, resolved, total
    )
}

struct Session {
    asi_dir: PathBuf,
    cfg_watcher: ConfigWatcher,
    last_cfg_poll: Instant,
    cfg: LeonidaConfig,
    settings: Settings,
    history: DialogueHistory,
    history_logger: DialogueFileLogger,
    history_dirty: bool,
    preview: bool,
    last_config_error: Option<String>,
    last_overlay_error: Option<String>,
    current_snap: HudSnapshot,
    engine: LiveProbeEngine,
    loader: Loader,
    pause_watch: Option<PauseWatch>,
    hidden_until: Option<Instant>,
    overlay: Option<OverlayHost>,
    overlay_init_logged: bool,
    input_hwnd: Option<usize>,
    next_overlay_retry_at: Instant,
    last_submitted_rev: u64,
    last_submitted_visible: bool,
    last_submitted_preview: bool,
    last_submitted_overhead: bool,
    settings_dirty: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.cfg.history.save_to_file {
            let remaining = self.history.flush_all_logs();
            self.history_logger.append(&remaining);
        }
    }
}

impl Session {
    fn new(vh: &ViceHook) -> Self {
        let module = HMODULE(ASI_MODULE_RAW.load(Ordering::SeqCst) as *mut _);
        let asi_dir = resolve_module_dir(module);
        let cfg_path = asi_dir.join("LeonidaSub.toml");
        let created = LeonidaConfig::save_default_if_missing(&cfg_path);
        let mut cfg_watcher = ConfigWatcher::new(cfg_path);
        let mut config_error = None;
        let current_cfg = created
            .and_then(|_| cfg_watcher.reload())
            .unwrap_or_else(|err| {
                config_error = Some(err);
                LeonidaConfig::default()
            });

        let layer_info = vh
            .layer_name()
            .unwrap_or_else(|| "unknown/0.3.x".to_string());
        vh.log(&format!(
            "[LeonidaSub] Init: hook_ver=0x{:X} game_ver=0x{:X} layer={} base=0x{:016X}",
            vh.hook_version(),
            vh.game_version(),
            layer_info,
            vh.game_base()
        ));

        // Resolve 1.0.2.1 memory anchors via verified AOB signatures
        let anchors = ResolvedAnchors::resolve(vh.game_base(), vh.game_version());
        let log_path = asi_dir.join("LeonidaSub.probe.log");
        let mut engine = LiveProbeEngine::new(anchors, log_path);
        engine.logger.line(&startup_line(
            vh.hook_version(),
            vh.game_version(),
            &layer_info,
            engine.anchors.coverage(),
        ));

        if let Some(err) = config_error {
            engine.logger.line(&format!(
                "Config: using defaults, could not read LeonidaSub.toml: {err}"
            ));
        }
        let mut loader = Loader::default();
        loader.request(&current_cfg, &asi_dir);
        let pause_watch = PauseWatch::new()
            .map_err(|e| engine.logger.line(&format!("Pause watch unavailable: {e}")))
            .ok();
        let history_logger = DialogueFileLogger::new(&asi_dir);
        Self {
            asi_dir,
            cfg_watcher,
            last_cfg_poll: Instant::now(),
            cfg: current_cfg.clone(),
            settings: Settings::default(),
            history: DialogueHistory::new(),
            history_logger,
            history_dirty: false,
            preview: false,
            last_config_error: None,
            last_overlay_error: None,
            current_snap: HudSnapshot::default(),
            engine,
            loader,
            pause_watch,
            hidden_until: None,
            overlay: None,
            overlay_init_logged: false,
            input_hwnd: None,
            next_overlay_retry_at: Instant::now(),
            last_submitted_rev: u64::MAX,
            last_submitted_visible: false,
            last_submitted_preview: false,
            last_submitted_overhead: false,
            settings_dirty: true,
        }
    }

    fn apply_config(&mut self, next: LeonidaConfig, force_reload: bool) {
        if force_reload || next.general.db_dir != self.cfg.general.db_dir {
            self.loader.request(&next, &self.asi_dir);
        }
        self.cfg = next;
        if let Some(overlay) = &self.overlay {
            overlay.update_config(Arc::new(self.cfg.clone()));
        }
        if self.preview {
            self.current_snap.probe_status = None;
        }
        self.last_config_error = None;
        self.current_snap.settings = None;
        self.settings_dirty = true;
        self.history_dirty = true;
        input::update(&self.cfg.hotkeys, self.settings.open, self.history.open);
    }

    fn config_error(&mut self, action: &str, err: anyhow::Error) {
        let message = format!("Config: {action} failed for LeonidaSub.toml: {err:#}");
        if self.last_config_error.as_ref() != Some(&message) {
            self.engine.logger.line(&message);
            self.last_config_error = Some(message);
        }
    }

    fn process_input(&mut self, in_view: bool) -> bool {
        let mut force_reload = false;
        let mut dump = false;
        let now = Instant::now();
        match input::take(in_view) {
            None if self.settings.open || self.history.open => {
                if self.settings.open {
                    self.settings.dismiss();
                    self.current_snap.settings = None;
                    self.settings_dirty = true;
                }
                if self.history.open {
                    self.history.close();
                    self.current_snap.history = None;
                    self.history_dirty = true;
                }
                input::update(&self.cfg.hotkeys, false, false);
            }
            Some(keys) if !keys.is_empty() => {
                let mut next = self.cfg.clone();
                let mut changed = false;
                for key in keys {
                    if self.history.open {
                        if self.cfg.hotkeys.action(key) == Some(Action::Panel) {
                            self.history.close();
                            self.current_snap.history = None;
                            self.history_dirty = true;
                            self.settings.open = true;
                            self.current_snap.settings = None;
                            self.settings_dirty = true;
                            continue;
                        }
                        match self.history.keyboard_input(key, &self.cfg, now) {
                            HistoryAction::None => (),
                            HistoryAction::Changed | HistoryAction::Closed => {
                                self.history_dirty = true;
                            }
                            HistoryAction::CopyText(text) => {
                                let _ = copy_to_clipboard_utf16(&text);
                                self.history_dirty = true;
                            }
                        }
                        continue;
                    }
                    if !self.settings.is_capturing()
                        && self.cfg.hotkeys.action(key) == Some(Action::History)
                        && self.cfg.history.enabled
                    {
                        if self.settings.open {
                            self.settings.dismiss();
                            self.current_snap.settings = None;
                            self.settings_dirty = true;
                        }
                        self.history.open_panel(false);
                        self.history_dirty = true;
                        continue;
                    }
                    match self.settings.input(key, &mut next) {
                        Event::None => (),
                        Event::Preview => self.preview = !self.preview,
                        Event::Reload => force_reload = true,
                        Event::Dump => dump = true,
                        Event::Changed => changed = true,
                    }
                }
                if changed {
                    match self.cfg_watcher.persist(&self.cfg, &next) {
                        Ok(()) => self.apply_config(next, false),
                        Err(e) => {
                            self.settings.save_failed();
                            self.config_error("save", e);
                        }
                    }
                }
                self.current_snap.settings = None;
                self.settings_dirty = true;
                input::update(&self.cfg.hotkeys, self.settings.open, self.history.open);
            }
            _ => (),
        }
        if in_view {
            let pad_btns = controller::take();
            if !pad_btns.is_empty() {
                let mut next = self.cfg.clone();
                let mut changed = false;
                for btn in pad_btns {
                    if btn == ControllerButton::ToggleHistoryCombo {
                        if self.cfg.history.enabled || self.history.open {
                            if self.settings.open {
                                self.settings.dismiss();
                                self.current_snap.settings = None;
                                self.settings_dirty = true;
                            }
                            self.history.toggle(true);
                            if !self.history.open {
                                self.current_snap.history = None;
                            }
                            self.history_dirty = true;
                        }
                        continue;
                    }
                    if self.history.open {
                        match self.history.controller_input(btn, now) {
                            HistoryAction::None => (),
                            HistoryAction::Changed | HistoryAction::Closed => {
                                self.history_dirty = true;
                            }
                            HistoryAction::CopyText(text) => {
                                let _ = copy_to_clipboard_utf16(&text);
                                self.history_dirty = true;
                            }
                        }
                        continue;
                    }
                    if self.settings.open {
                        match self.settings.controller_input(btn, &mut next) {
                            Event::None => (),
                            Event::Preview => self.preview = !self.preview,
                            Event::Reload => force_reload = true,
                            Event::Dump => dump = true,
                            Event::Changed => changed = true,
                        }
                    }
                }
                if changed {
                    match self.cfg_watcher.persist(&self.cfg, &next) {
                        Ok(()) => self.apply_config(next, false),
                        Err(e) => {
                            self.settings.save_failed();
                            self.config_error("save", e);
                        }
                    }
                }
                self.current_snap.settings = None;
                self.settings_dirty = true;
                input::update(&self.cfg.hotkeys, self.settings.open, self.history.open);
            }
        }
        if force_reload || self.last_cfg_poll.elapsed().as_secs() >= 1 {
            self.last_cfg_poll = Instant::now();
            let result = if force_reload {
                self.cfg_watcher.reload().map(Some)
            } else {
                self.cfg_watcher.try_poll_reload()
            };
            match result {
                Ok(Some(next)) => {
                    self.apply_config(next, force_reload);
                    self.engine
                        .logger
                        .line("Config: hot-reloaded LeonidaSub.toml");
                }
                Ok(None) => (),
                Err(e) => self.config_error("reload", e),
            }
        }
        dump
    }

    fn tick(&mut self, vh: &ViceHook) {
        let engine = &mut self.engine;
        let mut init_failed = false;
        if let Some(overlay) = &mut self.overlay {
            if let Some(init_res) = overlay.poll_init() {
                match init_res {
                    Ok(rep) => {
                        OVERLAY_HWND_RAW.store(overlay.raw_hwnd(), Ordering::Release);
                        OVERLAY_WAKE_RAW.store(overlay.wake_event_raw(), Ordering::Release);
                        if !self.overlay_init_logged {
                            engine.logger.line(&format!(
                                "Overlay: host OK backend={} device={} hwnd=0x{:X} {}x{} hdr={} os_white={:.1}nits fonts=({}/{})",
                                rep.backend.as_str(),
                                rep.device.as_str(),
                                overlay.raw_hwnd(),
                                rep.width,
                                rep.height,
                                rep.display_info.is_hdr,
                                rep.os_sdr_white_nits,
                                rep.native_font_family,
                                rep.ui_font_family
                            ));
                            vh.log(&format!(
                                "[LeonidaSub] Overlay host ready (backend={}, device={}, {}x{}, hdr={})",
                                rep.backend.as_str(),
                                rep.device.as_str(),
                                rep.width,
                                rep.height,
                                rep.display_info.is_hdr
                            ));
                            self.overlay_init_logged = true;
                        }
                        self.last_overlay_error = None;
                    }
                    Err(err) => {
                        let message =
                            format!("[OVERLAY_ERR] Overlay: init failed: {err:#}, retrying");
                        if self.last_overlay_error.as_ref() != Some(&message) {
                            engine.logger.line(&message);
                            self.last_overlay_error = Some(message);
                        }
                        init_failed = true;
                    }
                }
            }
            if !init_failed {
                let raw_hwnd = overlay.raw_hwnd();
                if raw_hwnd != 0 {
                    OVERLAY_HWND_RAW.store(raw_hwnd, Ordering::Release);
                }
                let (draw, error) = overlay.take_feedback();
                if let Some(error) = error {
                    engine.logger.line(&format!("[OVERLAY_ERR] {error}"));
                }
                if let Some(draw) = draw {
                    let (card, banner, caption) = draw.layers;
                    engine.logger.line(&format!(
                        "[M3_DRAW] card={card} banner={banner} caption={caption} preview={}",
                        draw.preview
                    ));
                }
            }
        }
        if init_failed {
            clear_overlay_handles();
            self.overlay.take();
            self.overlay_init_logged = false;
            self.next_overlay_retry_at = Instant::now() + Duration::from_secs(3);
        }
        if let Some(overlay) = &self.overlay {
            overlay.set_paused(false);
        }
        if HIDE_ON_INTERRUPT.swap(false, Ordering::AcqRel) {
            self.hidden_until = Some(Instant::now() + Duration::from_millis(300));
            if let Some(overlay) = &self.overlay {
                overlay.signal_interrupt();
            }
        }
        if self
            .input_hwnd
            .is_some_and(|hwnd| !unsafe { IsWindow(HWND(hwnd as *mut _)).as_bool() })
        {
            self.input_hwnd = None;
            input::detach();
        }
        if self.input_hwnd.is_none() {
            if let Some(hwnd) = find_game_window() {
                input::attach(hwnd, &self.cfg.hotkeys);
                self.input_hwnd = Some(hwnd);
            }
        }
        if self.overlay.is_none()
            && (self.cfg.general.enabled || self.settings.open || self.history.open || self.preview)
            && Instant::now() >= self.next_overlay_retry_at
        {
            if let Some(target_hwnd) = find_game_window() {
                match OverlayHost::spawn(
                    Arc::new(HudSnapshot::default()),
                    Arc::new(self.cfg.clone()),
                    OverlayHostOptions {
                        target_hwnd,
                        force_sdr: false,
                        backend_override: None,
                    },
                ) {
                    Ok(overlay) => {
                        OVERLAY_WAKE_RAW.store(overlay.wake_event_raw(), Ordering::Release);
                        *OVERLAY_PAUSED.lock() = Some(overlay.paused_handle());
                        self.overlay_init_logged = false;
                        self.last_submitted_rev = u64::MAX;
                        self.overlay = Some(overlay);
                    }
                    Err(err) => {
                        let message =
                            format!("[OVERLAY_ERR] Overlay: spawn failed: {err:#}, retrying");
                        if self.last_overlay_error.as_ref() != Some(&message) {
                            engine.logger.line(&message);
                            self.last_overlay_error = Some(message);
                        }
                        self.next_overlay_retry_at = Instant::now() + Duration::from_secs(3);
                    }
                }
            } else {
                self.next_overlay_retry_at = Instant::now() + Duration::from_millis(500);
            }
        }

        if self
            .overlay
            .as_ref()
            .is_some_and(|overlay| !overlay.is_alive())
        {
            clear_overlay_handles();
            self.overlay.take();
            self.overlay_init_logged = false;
            self.input_hwnd = None;
            input::detach();
            self.next_overlay_retry_at = Instant::now() + Duration::from_millis(500);
        }

        let in_view = vh.is_game_in_view()
            && self
                .hidden_until
                .is_none_or(|until| Instant::now() >= until);
        let force_dump = self.process_input(in_view);
        if self.history.open && in_view {
            if let Some(block_key) = vh.api().block_game_key {
                for vk in [0x26, 0x28, 0x25, 0x27, 0x21, 0x22, 0x23, 0x51, 0x45, 0x09, 0x43, 0xBF] {
                    unsafe { block_key(vk) };
                }
                if self.cfg.hotkeys.history_vk != 0 {
                    unsafe { block_key(self.cfg.hotkeys.history_vk as i32) };
                }
            }
        }
        let smoke_on = self.preview;
        let visible = self.cfg.general.enabled && in_view;
        let engine = &mut self.engine;

        let replacing = self.loader.active.is_some();
        if self.loader.poll(&mut engine.logger) {
            self.current_snap.settings = None;
            self.settings_dirty = true;
            if replacing {
                engine.reset_for_database();
                self.current_snap = HudSnapshot::default();
                self.last_submitted_rev = u64::MAX;
            }
        }
        self.current_snap.visible = visible;
        if visible || force_dump || (in_view && self.cfg.history.enabled) {
            engine.tick(
                self.loader.active.as_ref(),
                &self.cfg,
                &mut self.current_snap,
                force_dump,
                smoke_on,
            );
        }

        let now = Instant::now();
        let (scene_break, observations) = engine.drain_history();
        if scene_break {
            self.history.on_scene_break();
        }
        for obs in observations {
            if self.history.record(obs, &self.cfg, now) {
                self.history_dirty = true;
            }
        }
        if self.cfg.history.save_to_file {
            let done = self.history.take_completed_logs(now);
            self.history_logger.append(&done);
        } else {
            self.history.mark_all_logged();
        }
        if self.history.tick(now) {
            self.history_dirty = true;
        }

        if smoke_on && self.current_snap.probe_status.is_none() {
            use leonida_core::i18n::Message;
            self.current_snap.probe_status =
                Some(format!("LeonidaSub  ·  {}", Message::Preview.text()));
            self.settings_dirty = true;
        }
        if self.settings.open && self.current_snap.settings.is_none() {
            self.current_snap.settings = Some(self.settings.view(&self.cfg));
            self.settings_dirty = true;
        }
        if self.history.open && (self.history_dirty || self.current_snap.history.is_none()) {
            self.current_snap.history = Some(self.history.view(&self.cfg, now));
            self.history_dirty = true;
        } else if !self.history.open && self.current_snap.history.is_some() {
            self.current_snap.history = None;
            self.history_dirty = true;
        }
        if let Some(overlay) = &self.overlay {
            let has_overhead = !self.current_snap.overhead_captions.is_empty();
            let needs_submit = force_dump
                || self.settings_dirty
                || self.history_dirty
                || self.current_snap.revision != self.last_submitted_rev
                || visible != self.last_submitted_visible
                || smoke_on != self.last_submitted_preview
                || has_overhead
                || self.last_submitted_overhead;
            if needs_submit {
                overlay.submit(Arc::new(self.current_snap.clone()), smoke_on, force_dump);
                self.last_submitted_rev = self.current_snap.revision;
                self.last_submitted_visible = visible;
                self.last_submitted_preview = smoke_on;
                self.last_submitted_overhead = has_overhead;
                self.settings_dirty = false;
                self.history_dirty = false;
            }
            if let Some(watch) = &self.pause_watch {
                watch.pulse();
            }
        }
        self.engine.logger.flush_if_due();
    }
}

unsafe extern "C" fn script_main() {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(vh) = ViceHook::get() else {
            return;
        };
        if !acquire_process_singleton() {
            vh.log("[LeonidaSub] another copy is already active in this process");
            return;
        }
        let session = match lifetime::attach(Box::new(Session::new(vh))) {
            Ok(session) => session,
            Err(e) => {
                vh.log(&format!(
                    "[LeonidaSub] script fiber initialization failed: {e}"
                ));
                release_process_singleton();
                return;
            }
        };
        while !SHUTDOWN_FLAG.load(Ordering::Acquire) {
            (*session).tick(vh);
            vh.script_wait(0);
        }
        lifetime::detach();
    }));
    if result.is_err() {
        SHUTDOWN_FLAG.store(true, Ordering::Release);
        let hwnd = OVERLAY_HWND_RAW.load(Ordering::Acquire);
        clear_overlay_handles();
        emergency_hide_overlay_hwnd(hwnd);
        if let Some(vh) = ViceHook::get() {
            vh.log("[LeonidaSub] script thread panicked; stopped cleanly");
        }
        lifetime::detach();
        release_process_singleton();
    }
}

#[test]
fn startup_identifies_the_build_with_full_and_partial_coverage() {
    for resolved in [12, 25] {
        let line = startup_line(0x304, 0x6af783d4, "test", (resolved, 25));
        assert!(line.ends_with(&format!(
            "anchors={resolved}/25 LeonidaSub={}",
            env!("CARGO_PKG_VERSION")
        )));
    }
}

#[no_mangle]
pub extern "system" fn DllMain(
    module: HMODULE,
    reason: u32,
    reserved: *mut core::ffi::c_void,
) -> BOOL {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match reason {
        DLL_PROCESS_ATTACH => {
            unsafe {
                let _ = DisableThreadLibraryCalls(module);
            }
            ASI_MODULE_RAW.store(module.0 as usize, Ordering::SeqCst);
            SHUTDOWN_FLAG.store(false, Ordering::SeqCst);
            if let Ok(vh) = ViceHook::init() {
                vh.keyboard_handler_register(on_keyboard);
                vh.script_register(module, script_main);
            }
        }
        DLL_PROCESS_DETACH => {
            SHUTDOWN_FLAG.store(true, Ordering::SeqCst);
            clear_overlay_handles();
            if !reserved.is_null() {
                release_process_singleton();
                return;
            }
            let purged = lifetime::detach();
            release_process_singleton();
            // ViceHook already removed callbacks before deleting a suspended fiber.
            // A deferred DLL detach must not re-enter its script registry under the loader lock.
            if let Some(vh) = ViceHook::get().filter(|_| !purged) {
                vh.keyboard_handler_unregister(on_keyboard);
                vh.script_unregister(module);
            }
        }
        _ => {}
    }));
    BOOL(1)
}
