//! Dedicated Win32 click-through, event-driven DirectComposition overlay host thread.

use crate::dcomp::DCompRenderer;
use crate::hdr::DisplayColorInfo;
use crate::layered::LayeredRenderer;
use crate::police::PoliceView;
use crate::util::{
    cleanup_orphaned_dcomp_windows, compute_hud_content_hash, inset_overlay_rect,
    resolve_target_rect,
};
use anyhow::{Context, Result};
use leonida_core::config::{LeonidaConfig, RenderBackend, RenderDeviceMode};
use leonida_core::snapshot::HudSnapshot;
use parking_lot::{Mutex, RwLock};
use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{s, w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, FreeLibrary, HANDLE, HMODULE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::{
    FreeLibraryAndExitThread, GetModuleHandleExW, GetModuleHandleW, GetProcAddress,
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateThread, CreateWaitableTimerExW, SetEvent, SetWaitableTimer,
    WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, THREAD_CREATION_FLAGS,
    TIMER_ALL_ACCESS,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetForegroundWindow, IsIconic, IsWindow,
    IsWindowVisible, MsgWaitForMultipleObjectsEx, PeekMessageW, PostMessageW, RegisterClassExW,
    SetWindowPos, ShowWindow, TranslateMessage, UnregisterClassW, CS_HREDRAW, CS_VREDRAW,
    EVENT_SYSTEM_FOREGROUND, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT, SWP_ASYNCWINDOWPOS,
    SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOZORDER, SW_HIDE,
    SW_SHOWNOACTIVATE, WINEVENT_OUTOFCONTEXT, WM_CLOSE, WNDCLASSEXW, WNDPROC, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

const OVERLAY_CLASS_NAME: PCWSTR = w!("LeonidaSubDCompOverlay");
const RECREATE_DEBOUNCE: Duration = Duration::from_millis(500);
const MAX_CONSECUTIVE_ERRORS: u32 = 3;
const STOP_TIMEOUT_MS: u32 = 1500;

thread_local! {
    static HOOK_WAKE_EVENT: Cell<usize> = const { Cell::new(0) };
}

unsafe extern "system" fn foreground_win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    let raw = HOOK_WAKE_EVENT.with(|c| c.get());
    if raw != 0 {
        let _ = SetEvent(HANDLE(raw as *mut _));
    }
}

#[derive(Debug, Clone, Default)]
pub struct OverlayHostOptions {
    /// Target game window handle (`0` = cover primary monitor).
    pub target_hwnd: usize,
    /// Force SDR `B8G8R8A8_UNORM` mode even on HDR10 displays.
    pub force_sdr: bool,
    /// Optional explicit backend override (defaults to `config.render.backend`).
    pub backend_override: Option<RenderBackend>,
}

#[derive(Debug, Clone)]
pub struct OverlayInitReport {
    pub backend: RenderBackend,
    pub device: RenderDeviceMode,
    pub display_info: DisplayColorInfo,
    pub os_sdr_white_nits: f32,
    pub width: u32,
    pub height: u32,
    pub native_font_family: String,
    pub ui_font_family: String,
}

enum OverlayRenderer {
    DComp(Box<DCompRenderer>),
    Layered(Box<LayeredRenderer>),
}

impl OverlayRenderer {
    fn new(
        hwnd: HWND,
        rect: RECT,
        cfg: &LeonidaConfig,
        force_sdr: bool,
        backend: RenderBackend,
    ) -> Result<Self> {
        match backend {
            RenderBackend::Dcomp => Ok(Self::DComp(Box::new(DCompRenderer::new_with_mode(
                hwnd, rect, cfg, force_sdr, false,
            )?))),
            RenderBackend::SingleSwapchain => Ok(Self::DComp(Box::new(
                DCompRenderer::new_with_mode(hwnd, rect, cfg, force_sdr, true)?,
            ))),
            RenderBackend::Layered => Ok(Self::Layered(Box::new(LayeredRenderer::new(rect, cfg)?))),
        }
    }

    fn display_info(&self) -> DisplayColorInfo {
        match self {
            Self::DComp(r) => r.display_info(),
            Self::Layered(r) => r.display_info(),
        }
    }

    fn os_sdr_white_nits(&self) -> f32 {
        match self {
            Self::DComp(r) => r.os_sdr_white_nits(),
            Self::Layered(r) => r.os_sdr_white_nits(),
        }
    }

    fn native_font_family(&self) -> &str {
        match self {
            Self::DComp(r) => r.native_font_family(),
            Self::Layered(r) => r.native_font_family(),
        }
    }

    fn ui_font_family(&self) -> &str {
        match self {
            Self::DComp(r) => r.ui_font_family(),
            Self::Layered(r) => r.ui_font_family(),
        }
    }

    fn display_refresh_hz(&self, rect: RECT) -> u32 {
        match self {
            Self::DComp(r) => r.display_refresh_hz(rect),
            Self::Layered(r) => r.display_refresh_hz(rect),
        }
    }

    fn refresh_display_info(&mut self, rect: RECT, cfg: &LeonidaConfig) -> bool {
        match self {
            Self::DComp(r) => r.refresh_display_info(rect, cfg),
            Self::Layered(r) => r.check_device_ok(),
        }
    }

    fn suspend_for_hide(&mut self) {
        match self {
            Self::DComp(r) => {
                let _ = r.suspend_for_hide();
            }
            Self::Layered(r) => r.invalidate(),
        }
    }

    fn ensure_visual_attached(&mut self) {
        if let Self::DComp(r) = self {
            let _ = r.ensure_visual_attached();
        }
    }

    fn is_overhead_animating(&self) -> bool {
        match self {
            Self::DComp(r) => r.is_overhead_animating(),
            Self::Layered(_) => false,
        }
    }

    fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        match self {
            Self::DComp(r) => r.resize(width, height),
            Self::Layered(r) => r.resize(width, height),
        }
    }

    fn has_active_lyrics(&self, snapshot: &HudSnapshot, cfg: &LeonidaConfig) -> bool {
        match self {
            Self::DComp(r) => r.has_active_lyrics(snapshot, cfg),
            Self::Layered(r) => r.has_active_lyrics(snapshot, cfg),
        }
    }

    fn has_active_overhead(&self, snapshot: &HudSnapshot, cfg: &LeonidaConfig) -> bool {
        match self {
            Self::DComp(r) => r.has_active_overhead(snapshot, cfg),
            Self::Layered(r) => r.has_active_overhead(snapshot, cfg),
        }
    }

    fn has_active_hud_animations(&self, snapshot: &HudSnapshot, cfg: &LeonidaConfig) -> bool {
        match self {
            Self::DComp(r) => r.has_active_hud_animations(snapshot, cfg),
            Self::Layered(r) => r.has_active_hud_animations(snapshot, cfg),
        }
    }

    fn device_lost(err: &anyhow::Error) -> bool {
        DCompRenderer::device_lost(err) || LayeredRenderer::device_lost(err)
    }
}

struct ThreadHandle(HANDLE);

unsafe impl Send for ThreadHandle {}

struct OwnedEvent(HANDLE);

unsafe impl Send for OwnedEvent {}
unsafe impl Sync for OwnedEvent {}

impl OwnedEvent {
    fn new() -> Result<Self> {
        let handle = unsafe { CreateEventW(None, false, false, None) }
            .context("CreateEventW(wake_event) failed")?;
        Ok(Self(handle))
    }

    #[inline]
    fn raw(&self) -> usize {
        self.0 .0 as usize
    }

    #[inline]
    fn signal(&self) {
        unsafe {
            let _ = SetEvent(self.0);
        }
    }
}

impl Drop for OwnedEvent {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PresentedPolice {
    pub layers: (bool, bool, bool),
    pub preview: bool,
}

impl PresentedPolice {
    fn from_frame(snap: &HudSnapshot, cfg: &LeonidaConfig, preview: bool) -> Self {
        let layers = if snap.visible {
            PoliceView::from_hud(snap, cfg).layers()
        } else {
            (false, false, false)
        };
        Self { layers, preview }
    }

    fn record(&mut self, next: Self, force: bool) -> bool {
        std::mem::replace(self, next) != next || force
    }
}

#[derive(Default)]
struct FrameFeedback {
    preview: bool,
    dump: bool,
    draw: Option<PresentedPolice>,
    error: Option<String>,
    last_error: Option<Instant>,
}

impl FrameFeedback {
    fn failed(&mut self, err: &anyhow::Error) {
        if self
            .last_error
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(3))
        {
            self.error = Some(format!("{err:#}"));
            self.last_error = Some(Instant::now());
        }
    }
}

struct OverlayThreadArgs {
    snapshot: Arc<RwLock<Arc<HudSnapshot>>>,
    config: Arc<RwLock<Arc<LeonidaConfig>>>,
    seq: Arc<AtomicU64>,
    stop_flag: Arc<AtomicBool>,
    interrupt_flag: Arc<AtomicBool>,
    paused_flag: Arc<AtomicBool>,
    overlay_hwnd_slot: Arc<AtomicUsize>,
    alive: Arc<AtomicBool>,
    wake_event: Arc<OwnedEvent>,
    options: OverlayHostOptions,
    init_tx: mpsc::Sender<Result<OverlayInitReport>>,
    module_raw: usize,
    feedback: Arc<Mutex<FrameFeedback>>,
}

/// Manages the dedicated event-driven Win32 DirectComposition overlay thread.
pub struct OverlayHost {
    snapshot: Arc<RwLock<Arc<HudSnapshot>>>,
    config: Arc<RwLock<Arc<LeonidaConfig>>>,
    seq: Arc<AtomicU64>,
    stop_flag: Arc<AtomicBool>,
    interrupt_flag: Arc<AtomicBool>,
    paused_flag: Arc<AtomicBool>,
    overlay_hwnd: Arc<AtomicUsize>,
    alive: Arc<AtomicBool>,
    wake_event: Arc<OwnedEvent>,
    init_rx: Option<mpsc::Receiver<Result<OverlayInitReport>>>,
    init_report: Option<OverlayInitReport>,
    thread: Option<ThreadHandle>,
    feedback: Arc<Mutex<FrameFeedback>>,
}

impl OverlayHost {
    /// Non-blocking spawn of the overlay host thread. Poll readiness via `poll_init()`.
    pub fn spawn(
        snapshot: Arc<HudSnapshot>,
        config: Arc<LeonidaConfig>,
        options: OverlayHostOptions,
    ) -> Result<Self> {
        let snapshot = Arc::new(RwLock::new(snapshot));
        let config = Arc::new(RwLock::new(config));
        let seq = Arc::new(AtomicU64::new(1));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let interrupt_flag = Arc::new(AtomicBool::new(false));
        let paused_flag = Arc::new(AtomicBool::new(false));
        let overlay_hwnd = Arc::new(AtomicUsize::new(0));
        let alive = Arc::new(AtomicBool::new(false));
        let wake_event = Arc::new(OwnedEvent::new()?);
        let feedback = Arc::new(Mutex::new(FrameFeedback::default()));
        let (tx, rx) = mpsc::channel::<Result<OverlayInitReport>>();

        let module_raw = retain_self_module().map_or(0usize, |m| m.0 as usize);
        let args = Box::into_raw(Box::new(OverlayThreadArgs {
            snapshot: Arc::clone(&snapshot),
            config: Arc::clone(&config),
            seq: Arc::clone(&seq),
            stop_flag: Arc::clone(&stop_flag),
            interrupt_flag: Arc::clone(&interrupt_flag),
            paused_flag: Arc::clone(&paused_flag),
            overlay_hwnd_slot: Arc::clone(&overlay_hwnd),
            alive: Arc::clone(&alive),
            wake_event: Arc::clone(&wake_event),
            options,
            init_tx: tx,
            module_raw,
            feedback: Arc::clone(&feedback),
        }));

        let handle = match unsafe {
            CreateThread(
                None,
                0,
                Some(overlay_thread_proc),
                Some(args.cast::<c_void>()),
                THREAD_CREATION_FLAGS(0),
                None,
            )
        } {
            Ok(h) => ThreadHandle(h),
            Err(err) => {
                unsafe {
                    drop(Box::from_raw(args));
                    if module_raw != 0 {
                        let _ = FreeLibrary(HMODULE(module_raw as *mut _));
                    }
                }
                return Err(err).context("Failed to spawn DirectComposition overlay thread");
            }
        };

        Ok(Self {
            snapshot,
            config,
            seq,
            stop_flag,
            interrupt_flag,
            paused_flag,
            overlay_hwnd,
            alive,
            wake_event,
            init_rx: Some(rx),
            init_report: None,
            thread: Some(handle),
            feedback,
        })
    }

    /// Synchronous convenience wrapper used by `leonida-preview` and tests.
    pub fn start(
        snapshot: Arc<HudSnapshot>,
        config: Arc<LeonidaConfig>,
        options: OverlayHostOptions,
    ) -> Result<Self> {
        let mut host = Self::spawn(snapshot, config, options)?;
        let rx = host.init_rx.take().expect("init_rx present");
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(report)) => {
                host.init_report = Some(report);
                Ok(host)
            }
            Ok(Err(err)) => {
                host.stop();
                Err(err)
            }
            Err(err) => {
                host.signal_stop_nonblocking();
                if let Some(handle) = host.thread.take() {
                    unsafe {
                        let _ = WaitForSingleObject(handle.0, STOP_TIMEOUT_MS);
                        let _ = CloseHandle(handle.0);
                    }
                }
                Err(err).context("Timed out waiting for overlay initialization")
            }
        }
    }

    /// Poll non-blocking initialization result from the overlay thread.
    pub fn poll_init(&mut self) -> Option<Result<OverlayInitReport>> {
        let rx = self.init_rx.as_ref()?;
        match rx.try_recv() {
            Ok(Ok(report)) => {
                self.init_rx = None;
                self.init_report = Some(report.clone());
                Some(Ok(report))
            }
            Ok(Err(err)) => {
                self.init_rx = None;
                Some(Err(err))
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.init_rx = None;
                Some(Err(anyhow::anyhow!("Overlay thread exited during startup")))
            }
        }
    }

    pub fn is_ready(&self) -> bool {
        self.init_report.is_some()
    }

    pub fn init_report(&self) -> Option<&OverlayInitReport> {
        self.init_report.as_ref()
    }

    pub fn raw_hwnd(&self) -> usize {
        self.overlay_hwnd.load(Ordering::Acquire)
    }

    pub fn wake_event_raw(&self) -> usize {
        self.wake_event.raw()
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire) || self.init_rx.is_some()
    }

    /// Publish an immutable snapshot without cloning deep snapshot data.
    pub fn submit(&self, snap: Arc<HudSnapshot>, preview: bool, force_dump: bool) {
        *self.snapshot.write() = snap;
        {
            let mut feedback = self.feedback.lock();
            feedback.preview = preview;
            feedback.dump |= force_dump;
        }
        self.seq.fetch_add(1, Ordering::Release);
        self.wake_event.signal();
    }

    /// Publish updated immutable config and wake the overlay thread immediately.
    pub fn update_config(&self, cfg: Arc<LeonidaConfig>) {
        *self.config.write() = cfg;
        self.seq.fetch_add(1, Ordering::Release);
        self.wake_event.signal();
    }

    /// Request an immediate interrupt hide on the overlay thread without desyncing `is_shown`.
    pub fn signal_interrupt(&self) {
        self.interrupt_flag.store(true, Ordering::Release);
        self.wake_event.signal();
    }

    /// Share the sticky pause flag so watchdog timeouts keep the overlay hidden until the script resumes.
    pub fn paused_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.paused_flag)
    }

    /// Clear or set the sticky script-paused state and wake the overlay thread.
    pub fn set_paused(&self, paused: bool) {
        if self.paused_flag.swap(paused, Ordering::AcqRel) != paused {
            self.wake_event.signal();
        }
    }

    pub fn take_feedback(&self) -> (Option<PresentedPolice>, Option<String>) {
        let mut feedback = self.feedback.lock();
        (feedback.draw.take(), feedback.error.take())
    }

    /// Non-blocking stop signal safe to call from a keyboard hook or `DllMain(DLL_PROCESS_DETACH)`.
    pub fn signal_stop_nonblocking(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.wake_event.signal();
        let raw = self.overlay_hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Detach the thread handle without joining — MUST be used inside `DllMain(DLL_PROCESS_DETACH)`
    /// to avoid Windows OS Loader Lock deadlock.
    pub fn detach_for_dll_unload(&mut self) {
        self.signal_stop_nonblocking();
        if let Some(handle) = self.thread.take() {
            unsafe {
                let _ = CloseHandle(handle.0);
            }
        }
    }

    pub fn stop(&mut self) {
        self.signal_stop_nonblocking();
        if let Some(handle) = self.thread.take() {
            unsafe {
                let _ = WaitForSingleObject(handle.0, STOP_TIMEOUT_MS);
                let _ = CloseHandle(handle.0);
            }
        }
    }
}

impl Drop for OverlayHost {
    fn drop(&mut self) {
        self.stop();
    }
}

struct HighResPacer {
    timer: Option<HANDLE>,
}

impl HighResPacer {
    fn new() -> Self {
        let timer = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
            .ok()
        };
        Self { timer }
    }

    /// Sleep up to `dur`, waking immediately if `wake_event` is signaled or window messages arrive.
    /// Uses the high-resolution waitable timer ONLY for active sub-25ms motion pacing so idle waits
    /// never raise Windows's global timer interrupt frequency.
    fn wait_events(&self, wake_event: HANDLE, dur: Duration) {
        if dur.is_zero() {
            return;
        }
        let mut handles = [wake_event, HANDLE::default()];
        let mut count = 1u32;
        if dur < Duration::from_millis(25) {
            if let Some(timer) = self.timer {
                let ticks = -((dur.as_nanos() / 100).max(1) as i64);
                unsafe {
                    if SetWaitableTimer(timer, &ticks, 0, None, None, false).is_ok() {
                        handles[1] = timer;
                        count = 2;
                    }
                }
            }
        }
        let timeout_ms = if count == 2 {
            dur.as_millis().saturating_add(20).min(u32::MAX as u128) as u32
        } else {
            dur.as_millis().min(u32::MAX as u128) as u32
        };
        unsafe {
            let _ = MsgWaitForMultipleObjectsEx(
                Some(&handles[..count as usize]),
                timeout_ms,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
        }
    }
}

impl Drop for HighResPacer {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take() {
            unsafe {
                let _ = CloseHandle(timer);
            }
        }
    }
}

struct WinEventHookGuard(HWINEVENTHOOK);

impl Drop for WinEventHookGuard {
    fn drop(&mut self) {
        HOOK_WAKE_EVENT.with(|c| c.set(0));
        if !self.0 .0.is_null() {
            unsafe {
                let _ = UnhookWinEvent(self.0);
            }
        }
    }
}

fn retain_self_module() -> Option<HMODULE> {
    let mut handle = HMODULE::default();
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            PCWSTR(overlay_thread_proc as *const () as *const u16),
            &mut handle,
        )
        .ok()
        .map(|()| handle)
    }
}

unsafe extern "system" fn overlay_thread_proc(param: *mut c_void) -> u32 {
    let module_raw = {
        let args = Box::from_raw(param.cast::<OverlayThreadArgs>());
        let module_raw = args.module_raw;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_overlay_thread_inner(*args);
        }));
        module_raw
    };
    if module_raw != 0 {
        FreeLibraryAndExitThread(HMODULE(module_raw as *mut _), 0);
    }
    0
}

fn run_overlay_thread_inner(args: OverlayThreadArgs) {
    let OverlayThreadArgs {
        snapshot,
        config,
        seq,
        stop_flag,
        interrupt_flag,
        paused_flag,
        overlay_hwnd_slot,
        alive,
        wake_event,
        options,
        init_tx,
        feedback,
        ..
    } = args;

    struct AliveGuard(Arc<AtomicBool>);
    impl Drop for AliveGuard {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    let _alive_guard = AliveGuard(alive);

    unsafe {
        // Scope Per-Monitor V2 strictly to our dedicated overlay thread.
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    // Install foreground-change WinEvent hook (NO WINEVENT_SKIPOWNPROCESS because DLL runs inside GTA6.exe).
    HOOK_WAKE_EVENT.with(|c| c.set(wake_event.raw()));
    let _win_event_guard = unsafe {
        let h = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(foreground_win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        WinEventHookGuard(h)
    };

    let result = (|| -> Result<(
        HWND,
        HMODULE,
        OverlayRenderer,
        RECT,
        RenderBackend,
        RenderDeviceMode,
    )> {
        let rect = resolve_target_rect(options.target_hwnd)
            .map(inset_overlay_rect)
            .context("No drawable client area")?;
        let initial_cfg = Arc::clone(&config.read());
        let backend = options
            .backend_override
            .unwrap_or(initial_cfg.render.backend);
        let device = initial_cfg.render.device;
        let (hwnd, class_module) = create_overlay_window(rect, backend)?;
        cleanup_orphaned_dcomp_windows(hwnd);
        let renderer = OverlayRenderer::new(hwnd, rect, &initial_cfg, options.force_sdr, backend)
            .inspect_err(|_| destroy_overlay_window(hwnd, class_module))?;
        Ok((hwnd, class_module, renderer, rect, backend, device))
    })();

    let (
        mut hwnd,
        mut class_module,
        renderer,
        mut last_rect,
        mut active_backend,
        mut active_device,
    ) = match result {
        Ok(ok) => {
            overlay_hwnd_slot.store(ok.0 .0 as usize, Ordering::Release);
            _alive_guard.0.store(true, Ordering::Release);
            let report = OverlayInitReport {
                backend: ok.4,
                device: ok.5,
                display_info: ok.2.display_info(),
                os_sdr_white_nits: ok.2.os_sdr_white_nits(),
                width: (ok.3.right - ok.3.left).max(1) as u32,
                height: (ok.3.bottom - ok.3.top).max(1) as u32,
                native_font_family: ok.2.native_font_family().to_string(),
                ui_font_family: ok.2.ui_font_family().to_string(),
            };
            if init_tx.send(Ok(report)).is_err() {
                stop_flag.store(true, Ordering::Release);
            }
            ok
        }
        Err(err) => {
            let _ = init_tx.send(Err(err));
            unsafe { CoUninitialize() };
            return;
        }
    };

    let start_time = Instant::now();
    let pacer = HighResPacer::new();
    let mut last_hud_frame = start_time;
    let mut last_overhead_frame = start_time;
    let mut display_hz = renderer.display_refresh_hz(last_rect);
    let mut current = Some(renderer);
    let mut next_retry = start_time;
    let mut consecutive_errors = 0u32;
    let mut stable_foreground_since: Option<Instant> =
        (options.target_hwnd == 0).then_some(start_time);
    let mut last_display_check = start_time;
    let mut is_shown;
    let mut target_eligible = options.target_hwnd == 0;
    let mut last_hud_content = None;
    let mut last_rendered_visible = false;
    let mut last_had_hud_content = false;
    let mut last_rect_check = start_time - Duration::from_secs(1);
    let mut last_seen_seq = 0u64;
    let mut lyrics_synced = false;
    let mut presented = PresentedPolice::default();
    let mut dump_pending = false;
    let report_error = |err: &anyhow::Error| feedback.lock().failed(err);
    let mut report_draw = |draw: PresentedPolice, force: bool| {
        if presented.record(draw, force) {
            feedback.lock().draw = Some(draw);
        }
    };

    while !stop_flag.load(Ordering::Relaxed) {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        if !unsafe { IsWindow(hwnd).as_bool() } {
            break;
        }
        if options.target_hwnd != 0
            && !unsafe { IsWindow(HWND(options.target_hwnd as *mut _)).as_bool() }
        {
            break;
        }

        // Sync tracked visibility with real HWND visibility so out-of-band hides never stall UI.
        is_shown = unsafe { IsWindowVisible(hwnd).as_bool() };

        let cfg = Arc::clone(&config.read());
        let desired_backend = options.backend_override.unwrap_or(cfg.render.backend);
        let desired_device = cfg.render.device;
        if desired_backend != active_backend || desired_device != active_device {
            if let Some(ref mut r) = current {
                r.suspend_for_hide();
            }
            current = None;
            consecutive_errors = 0;
            last_hud_content = None;
            if desired_backend != active_backend {
                is_shown = false;
                overlay_hwnd_slot.store(0, Ordering::Release);
                destroy_overlay_window(hwnd, class_module);
                report_draw(PresentedPolice::default(), false);
                if let Ok((new_hwnd, new_mod)) =
                    create_overlay_window(last_rect, desired_backend).inspect_err(report_error)
                {
                    hwnd = new_hwnd;
                    class_module = new_mod;
                    active_backend = desired_backend;
                    active_device = desired_device;
                    overlay_hwnd_slot.store(hwnd.0 as usize, Ordering::Release);
                    next_retry = Instant::now() + RECREATE_DEBOUNCE;
                } else {
                    break;
                }
            } else {
                active_device = desired_device;
                next_retry = Instant::now() + RECREATE_DEBOUNCE;
            }
        }

        let now = Instant::now();
        let target = HWND(options.target_hwnd as *mut _);
        let focused = options.target_hwnd == 0
            || unsafe {
                IsWindowVisible(target).as_bool()
                    && !IsIconic(target).as_bool()
                    && (!cfg.general.hide_when_unfocused || GetForegroundWindow() == target)
            };
        if focused {
            if stable_foreground_since.is_none() {
                stable_foreground_since = Some(now);
            }
        } else {
            stable_foreground_since = None;
        }

        let interrupted = interrupt_flag.swap(false, Ordering::AcqRel);
        let script_paused = paused_flag.load(Ordering::Acquire);
        let visible = focused && !interrupted && !script_paused;

        if visible != target_eligible || last_rect_check.elapsed() >= Duration::from_millis(250) {
            last_rect_check = now;
            let rect = visible
                .then(|| resolve_target_rect(options.target_hwnd).map(inset_overlay_rect))
                .flatten();
            target_eligible = rect.is_some();
            if let Some(rect) = rect {
                let moved = rect != last_rect;
                if moved || last_display_check.elapsed() >= Duration::from_secs(3) {
                    let width = (rect.right - rect.left).max(1);
                    let height = (rect.bottom - rect.top).max(1);
                    if moved {
                        unsafe {
                            let _ = SetWindowPos(
                                hwnd,
                                HWND::default(),
                                rect.left,
                                rect.top,
                                width,
                                height,
                                SWP_NOACTIVATE
                                    | SWP_NOZORDER
                                    | SWP_NOOWNERZORDER
                                    | SWP_NOSENDCHANGING
                                    | SWP_ASYNCWINDOWPOS,
                            );
                        }
                        last_rect = rect;
                        last_hud_content = None;
                    }
                    if let Some(r) = current.as_mut() {
                        display_hz = r.display_refresh_hz(rect);
                        if !r.refresh_display_info(rect, &cfg)
                            || (moved
                                && r.resize(width as u32, height as u32)
                                    .inspect_err(report_error)
                                    .is_err())
                        {
                            r.suspend_for_hide();
                            current = None;
                            next_retry = now + RECREATE_DEBOUNCE;
                        }
                    }
                    last_display_check = now;
                }
            }
        }

        if current.is_none() {
            if is_shown {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                is_shown = false;
            }
            let steady_focus = stable_foreground_since
                .is_some_and(|since| now.saturating_duration_since(since) >= RECREATE_DEBOUNCE);
            if target_eligible && steady_focus && now >= next_retry {
                current =
                    OverlayRenderer::new(hwnd, last_rect, &cfg, options.force_sdr, active_backend)
                        .inspect_err(report_error)
                        .ok();
                if let Some(ref r) = current {
                    display_hz = r.display_refresh_hz(last_rect);
                    consecutive_errors = 0;
                }
                last_hud_content = None;
                next_retry = now + Duration::from_secs(3);
            }
        }

        let Some(renderer) = current.as_mut() else {
            if !unsafe { IsWindowVisible(hwnd).as_bool() } {
                report_draw(PresentedPolice::default(), false);
            }
            pacer.wait_events(wake_event.0, Duration::from_millis(50));
            continue;
        };

        let cur_seq = seq.load(Ordering::Acquire);
        let (snap, preview) = {
            let snap = Arc::clone(&snapshot.read());
            let mut status = feedback.lock();
            dump_pending |= std::mem::take(&mut status.dump);
            (snap, status.preview)
        };
        let seq_changed = cur_seq != last_seen_seq;
        last_seen_seq = cur_seq;

        let hud_content = compute_hud_content_hash(&snap, &cfg);
        let has_hud_content = hud_content.is_some();
        let has_lyrics = renderer.has_active_lyrics(&snap, &cfg);
        let has_overhead = renderer.has_active_overhead(&snap, &cfg);
        let hud_animating = renderer.has_active_hud_animations(&snap, &cfg);
        let want_window_visible = should_show_overlay(
            target_eligible,
            &snap,
            &cfg,
            has_hud_content,
            has_lyrics,
            has_overhead,
            hud_animating,
        );

        if want_window_visible != is_shown {
            if !want_window_visible {
                renderer.suspend_for_hide();
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            } else {
                renderer.ensure_visual_attached();
                unsafe {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
            is_shown = want_window_visible;
            last_hud_content = None;
            last_had_hud_content = false;
            lyrics_synced = false;
        }

        if !is_shown {
            report_draw(
                PresentedPolice {
                    preview,
                    ..Default::default()
                },
                std::mem::take(&mut dump_pending),
            );
            last_hud_content = None;
            last_had_hud_content = false;
            lyrics_synced = false;
            pacer.wait_events(wake_event.0, Duration::from_millis(250));
            continue;
        }

        let hud_dirty = dump_pending
            || hud_content != last_hud_content
            || snap.visible != last_rendered_visible
            || has_hud_content != last_had_hud_content;
        let hud_anim_due = hud_animating && (now - last_hud_frame) >= Duration::from_millis(66);
        let lyrics_due = has_lyrics && (seq_changed || !lyrics_synced);
        let overhead_due = has_overhead && (seq_changed || renderer.is_overhead_animating());
        let plan = frame_update_plan(hud_dirty || hud_anim_due, lyrics_due, overhead_due);

        if plan.any() {
            let frame_start = Instant::now();
            let mut lost = false;
            let mut hud_presented = false;
            let mut frame_error = false;

            match renderer {
                OverlayRenderer::DComp(r) if !r.is_single_swapchain() => {
                    if plan.overhead {
                        let dt_overhead =
                            (now - last_overhead_frame).as_secs_f32().clamp(0.001, 0.1);
                        last_overhead_frame = now;
                        if let Err(err) =
                            r.update_overhead_only(&snap, &cfg, dt_overhead, seq_changed)
                        {
                            report_error(&err);
                            frame_error = true;
                            if OverlayRenderer::device_lost(&err) {
                                lost = true;
                            }
                        }
                    }

                    if !lost && plan.lyrics {
                        match r.update_lyrics_only(&snap, &cfg) {
                            Ok(_) => lyrics_synced = true,
                            Err(err) => {
                                report_error(&err);
                                frame_error = true;
                                if OverlayRenderer::device_lost(&err) {
                                    lost = true;
                                }
                            }
                        }
                    }

                    if !lost && plan.hud {
                        let dt_hud = (now - last_hud_frame).as_secs_f32().clamp(0.001, 0.1);
                        let elapsed_sec = (now - start_time).as_secs_f32();
                        match r
                            .render_hud_frame(&snap, &cfg, dt_hud, elapsed_sec)
                            .inspect_err(report_error)
                        {
                            Ok(true) => {
                                hud_presented = true;
                                last_hud_frame = now;
                                last_hud_content = hud_content;
                                last_rendered_visible = snap.visible;
                                last_had_hud_content = has_hud_content;
                            }
                            Err(err) => {
                                frame_error = true;
                                if OverlayRenderer::device_lost(&err) {
                                    lost = true;
                                }
                                last_hud_content = None;
                            }
                            _ => last_hud_content = None,
                        }
                    }
                }
                OverlayRenderer::DComp(r) => {
                    let dt_hud = (now - last_hud_frame).as_secs_f32().clamp(0.001, 0.1);
                    let elapsed_sec = (now - start_time).as_secs_f32();
                    match r
                        .render_hud_frame(&snap, &cfg, dt_hud, elapsed_sec)
                        .inspect_err(report_error)
                    {
                        Ok(true) => {
                            hud_presented = true;
                            lyrics_synced = true;
                            last_hud_frame = now;
                            last_overhead_frame = now;
                            last_hud_content = hud_content;
                            last_rendered_visible = snap.visible;
                            last_had_hud_content = has_hud_content;
                        }
                        Err(err) => {
                            frame_error = true;
                            if OverlayRenderer::device_lost(&err) {
                                lost = true;
                            }
                            last_hud_content = None;
                        }
                        _ => last_hud_content = None,
                    }
                }
                OverlayRenderer::Layered(r) => {
                    let dt_hud = (now - last_hud_frame).as_secs_f32().clamp(0.001, 0.1);
                    let elapsed_sec = (now - start_time).as_secs_f32();
                    match r
                        .render_frame(hwnd, last_rect, &snap, &cfg, dt_hud, elapsed_sec)
                        .inspect_err(report_error)
                    {
                        Ok(true) => {
                            hud_presented = true;
                            lyrics_synced = true;
                            last_hud_frame = now;
                            last_overhead_frame = now;
                            last_hud_content = hud_content;
                            last_rendered_visible = snap.visible;
                            last_had_hud_content = has_hud_content;
                        }
                        Ok(false) => {
                            last_hud_content = hud_content;
                            last_rendered_visible = snap.visible;
                            last_had_hud_content = has_hud_content;
                        }
                        Err(err) => {
                            frame_error = true;
                            if OverlayRenderer::device_lost(&err) {
                                lost = true;
                            }
                            last_hud_content = None;
                        }
                    }
                }
            }

            if hud_presented {
                report_draw(
                    PresentedPolice::from_frame(&snap, &cfg, preview),
                    std::mem::take(&mut dump_pending),
                );
            }

            if frame_error {
                consecutive_errors = consecutive_errors.saturating_add(1);
                if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                    lost = true;
                }
            } else {
                consecutive_errors = 0;
            }

            if lost {
                renderer.suspend_for_hide();
                current = None;
                next_retry = now + RECREATE_DEBOUNCE;
                consecutive_errors = 0;
                lyrics_synced = false;
            } else if plan.overhead && renderer.is_overhead_animating() {
                let max_allowed = if active_backend == RenderBackend::Layered
                    || active_device == RenderDeviceMode::Warp
                {
                    60
                } else {
                    120
                };
                let cap_fps = if cfg.render.max_fps > 0 {
                    cfg.render.max_fps.clamp(30, max_allowed)
                } else {
                    display_hz.clamp(60, max_allowed)
                };
                let target_dt = Duration::from_secs_f64(1.0 / cap_fps as f64);
                let spent = frame_start.elapsed();
                if spent < target_dt {
                    pacer.wait_events(wake_event.0, target_dt - spent);
                }
            } else {
                // Static HUD or GPU-animated lyrics: sleep event-driven with zero spinning.
                pacer.wait_events(wake_event.0, Duration::from_millis(250));
            }
        } else {
            pacer.wait_events(wake_event.0, Duration::from_millis(250));
        }
    }

    overlay_hwnd_slot.store(0, Ordering::Release);
    drop(current);
    destroy_overlay_window(hwnd, class_module);
    report_draw(PresentedPolice::default(), false);
    unsafe {
        CoUninitialize();
    }
}

fn self_module_handle() -> Result<HMODULE> {
    let mut handle = HMODULE::default();
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(overlay_thread_proc as *const () as *const u16),
            &mut handle,
        )
    }
    .context("GetModuleHandleExW failed for overlay module")?;
    Ok(handle)
}

fn system_def_window_proc() -> Result<WNDPROC> {
    let user32 = unsafe { GetModuleHandleW(w!("user32.dll")) }
        .context("GetModuleHandleW(user32.dll) failed")?;
    let proc = unsafe { GetProcAddress(user32, s!("DefWindowProcW")) }
        .context("GetProcAddress(user32!DefWindowProcW) failed")?;
    Ok(Some(unsafe {
        std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
        >(proc)
    }))
}

fn destroy_overlay_window(hwnd: HWND, class_module: HMODULE) {
    unsafe {
        let _ = DestroyWindow(hwnd);
        let _ = UnregisterClassW(OVERLAY_CLASS_NAME, class_module);
    }
}

/// Create an UNOWNED top-most click-through popup window.
/// Never couples cross-thread ownership with GTA VI's UI thread (eliminates Alt-Tab deadlocks).
/// Never calls `SetLayeredWindowAttributes` so DirectComposition and `UpdateLayeredWindow` both work.
fn create_overlay_window(rect: RECT, backend: RenderBackend) -> Result<(HWND, HMODULE)> {
    let hinstance = self_module_handle()?;
    let wnd_proc = system_def_window_proc()?;

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: wnd_proc,
        hInstance: hinstance.into(),
        lpszClassName: OVERLAY_CLASS_NAME,
        ..Default::default()
    };
    unsafe {
        let _ = UnregisterClassW(OVERLAY_CLASS_NAME, hinstance);
        RegisterClassExW(&wc);
    }

    let mut ex_style =
        WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
    if backend != RenderBackend::Layered {
        ex_style |= WS_EX_NOREDIRECTIONBITMAP;
    }

    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            OVERLAY_CLASS_NAME,
            w!("LeonidaSub Overlay"),
            WS_POPUP,
            rect.left,
            rect.top,
            (rect.right - rect.left).max(1),
            (rect.bottom - rect.top).max(1),
            HWND::default(),
            None,
            hinstance,
            None,
        )
    }
    .inspect_err(|_| unsafe {
        let _ = UnregisterClassW(OVERLAY_CLASS_NAME, hinstance);
    })
    .context("CreateWindowExW for overlay failed")?;

    Ok((hwnd, hinstance))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FrameUpdatePlan {
    hud: bool,
    lyrics: bool,
    overhead: bool,
}

impl FrameUpdatePlan {
    fn any(self) -> bool {
        self.hud || self.lyrics || self.overhead
    }
}

fn frame_update_plan(hud_due: bool, has_lyrics: bool, has_overhead: bool) -> FrameUpdatePlan {
    FrameUpdatePlan {
        hud: hud_due,
        lyrics: has_lyrics,
        overhead: has_overhead,
    }
}

fn should_show_overlay(
    target_eligible: bool,
    snap: &HudSnapshot,
    cfg: &LeonidaConfig,
    has_hud_content: bool,
    has_lyrics: bool,
    has_overhead: bool,
    hud_animating: bool,
) -> bool {
    target_eligible
        && (snap.settings.is_some()
            || snap.history.is_some()
            || (snap.visible
                && cfg.render.opacity > 0.01
                && (has_hud_content || has_lyrics || has_overhead || hud_animating)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overhead::OverheadAnimator;
    use leonida_core::panel::Settings;
    use leonida_core::snapshot::OverheadCaption;

    #[test]
    fn presentation_tracks_drawn_layers_preview_and_forced_samples() {
        let mut snap = HudSnapshot {
            visible: true,
            ..Default::default()
        };
        snap.police.visible = true;
        snap.police.caption_visible = true;
        snap.police.caption_alpha = 1.0;
        snap.police.caption_source = "All units".into();
        let mut cfg = LeonidaConfig::default();
        let mut previous = PresentedPolice::default();
        let draw = PresentedPolice::from_frame(&snap, &cfg, false);
        assert_eq!(draw.layers, (false, false, true));
        assert!(previous.record(draw, false));
        assert!(!previous.record(draw, false));
        assert!(previous.record(draw, true));
        assert!(previous.record(PresentedPolice::from_frame(&snap, &cfg, true), false));
        snap.visible = false;
        assert_eq!(
            PresentedPolice::from_frame(&snap, &cfg, false),
            PresentedPolice::default()
        );
        snap.visible = true;
        cfg.render.opacity = 0.0;
        assert_eq!(
            PresentedPolice::from_frame(&snap, &cfg, false),
            PresentedPolice::default()
        );
        cfg.render.opacity = 1.0;
        cfg.police.show_caption = false;
        assert_eq!(
            PresentedPolice::from_frame(&snap, &cfg, false),
            PresentedPolice::default()
        );
    }

    #[test]
    fn static_hud_keeps_tracking_speech_until_fade_out_finishes() {
        let mut cfg = LeonidaConfig::default();
        cfg.npc.fade_in_ms = 50;
        cfg.npc.fade_out_ms = 100;
        let mut snap = HudSnapshot {
            visible: true,
            ..Default::default()
        };
        let initial = compute_hud_content_hash(&snap, &cfg);
        let mut anim = OverheadAnimator::default();
        snap.overhead_captions.push(OverheadCaption {
            entity_id: 7,
            screen_x: 0.4,
            screen_y: 0.3,
            distance_m: 6.0,
            distance_scale: 1.0,
            alpha: 1.0,
            source: "First".into(),
        });
        assert_eq!(
            frame_update_plan(true, false, true),
            FrameUpdatePlan {
                hud: true,
                lyrics: false,
                overhead: true
            }
        );
        assert_eq!(compute_hud_content_hash(&snap, &cfg), initial);
        anim.step(&snap.overhead_captions, &cfg.npc, 0.05);
        assert_eq!(anim.resolved_captions().len(), 1);
        snap.overhead_captions[0].source = "Second".into();
        anim.step(&snap.overhead_captions, &cfg.npc, 0.05);
        assert_eq!(anim.resolved_captions()[0].source, "Second");
        snap.overhead_captions.clear();
        anim.step(&snap.overhead_captions, &cfg.npc, 0.05);
        assert!(anim.has_any());
        anim.step(&snap.overhead_captions, &cfg.npc, 0.10);
        assert!(!anim.has_any());
    }

    #[test]
    fn show_overlay_respects_settings_visibility_and_focus() {
        let cfg = LeonidaConfig::default();
        let mut snap = HudSnapshot::default();
        assert!(!should_show_overlay(
            true, &snap, &cfg, false, false, false, false
        ));
        snap.settings = Some(Settings::default().view(&cfg));
        assert!(should_show_overlay(
            true, &snap, &cfg, false, false, false, false
        ));
        assert!(!should_show_overlay(
            false, &snap, &cfg, false, false, false, false
        ));
    }
}
