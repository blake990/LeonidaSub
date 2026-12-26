//! Non-blocking PlayStation controller input for the settings menu.
//! Supports both:
//! - XInput (Steam Input, DS4Windows, Xbox-compatible wrappers) via dynamic `xinput1_4.dll` load.
//! - Native Sony DualShock 4 & DualSense over USB or Bluetooth via Windows HID.
//!
//! Only polls actively while the settings panel is open (near-zero CPU cost during normal play).

use leonida_core::panel::ControllerButton;
use parking_lot::Mutex;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const POLL_INTERVAL_OPEN: Duration = Duration::from_millis(16);
const POLL_INTERVAL_CLOSED: Duration = Duration::from_millis(32);
const REPEAT_INITIAL_DELAY: Duration = Duration::from_millis(320);
const REPEAT_INTERVAL: Duration = Duration::from_millis(90);

const SONY_VID: u16 = 0x054C;
const DS4_PID_V1: u16 = 0x05C4;
const DS4_PID_V2: u16 = 0x09CC;
const DUALSENSE_PID: u16 = 0x0CE6;
const DUALSENSE_EDGE_PID: u16 = 0x0DF2;

// XInput bitmasks
const XINPUT_DPAD_UP: u16 = 0x0001;
const XINPUT_DPAD_DOWN: u16 = 0x0002;
const XINPUT_DPAD_LEFT: u16 = 0x0004;
const XINPUT_DPAD_RIGHT: u16 = 0x0008;
const XINPUT_LEFT_THUMB: u16 = 0x0040;
const XINPUT_RIGHT_THUMB: u16 = 0x0080;
const XINPUT_LB: u16 = 0x0100;
const XINPUT_RB: u16 = 0x0200;
const XINPUT_A: u16 = 0x1000;
const XINPUT_B: u16 = 0x2000;
const XINPUT_X: u16 = 0x4000;
const XINPUT_Y: u16 = 0x8000;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ButtonMask(u16);

impl ButtonMask {
    pub const UP: u16 = 1 << 0;
    pub const DOWN: u16 = 1 << 1;
    pub const LEFT: u16 = 1 << 2;
    pub const RIGHT: u16 = 1 << 3;
    pub const CROSS: u16 = 1 << 4;
    pub const SQUARE: u16 = 1 << 5;
    pub const CIRCLE: u16 = 1 << 6;
    pub const L1: u16 = 1 << 7;
    pub const R1: u16 = 1 << 8;
    pub const TRIANGLE: u16 = 1 << 9;
    pub const L3: u16 = 1 << 10;
    pub const R3: u16 = 1 << 11;

    #[inline]
    fn from_hat(hat: u8) -> u16 {
        match hat & 0x0F {
            0 => Self::UP,
            1 => Self::UP | Self::RIGHT,
            2 => Self::RIGHT,
            3 => Self::DOWN | Self::RIGHT,
            4 => Self::DOWN,
            5 => Self::DOWN | Self::LEFT,
            6 => Self::LEFT,
            7 => Self::UP | Self::LEFT,
            _ => 0,
        }
    }

    fn from_sony_bytes(hat_and_face: u8, shoulder: u8) -> Self {
        let mut bits = Self::from_hat(hat_and_face);
        if hat_and_face & 0x10 != 0 {
            bits |= Self::SQUARE;
        }
        if hat_and_face & 0x20 != 0 {
            bits |= Self::CROSS;
        }
        if hat_and_face & 0x40 != 0 {
            bits |= Self::CIRCLE;
        }
        if hat_and_face & 0x80 != 0 {
            bits |= Self::TRIANGLE;
        }
        if shoulder & 0x01 != 0 {
            bits |= Self::L1;
        }
        if shoulder & 0x02 != 0 {
            bits |= Self::R1;
        }
        if shoulder & 0x40 != 0 {
            bits |= Self::L3;
        }
        if shoulder & 0x80 != 0 {
            bits |= Self::R3;
        }
        Self(bits)
    }

    pub fn from_xinput(w: u16) -> Self {
        let mut bits = 0u16;
        if w & XINPUT_DPAD_UP != 0 {
            bits |= Self::UP;
        }
        if w & XINPUT_DPAD_DOWN != 0 {
            bits |= Self::DOWN;
        }
        if w & XINPUT_DPAD_LEFT != 0 {
            bits |= Self::LEFT;
        }
        if w & XINPUT_DPAD_RIGHT != 0 {
            bits |= Self::RIGHT;
        }
        if w & XINPUT_A != 0 {
            bits |= Self::CROSS;
        }
        if w & XINPUT_X != 0 {
            bits |= Self::SQUARE;
        }
        if w & XINPUT_Y != 0 {
            bits |= Self::TRIANGLE;
        }
        if w & XINPUT_B != 0 {
            bits |= Self::CIRCLE;
        }
        if w & XINPUT_LB != 0 {
            bits |= Self::L1;
        }
        if w & XINPUT_RB != 0 {
            bits |= Self::R1;
        }
        if w & XINPUT_LEFT_THUMB != 0 {
            bits |= Self::L3;
        }
        if w & XINPUT_RIGHT_THUMB != 0 {
            bits |= Self::R3;
        }
        Self(bits)
    }

    /// Decode a Sony DualShock 4 or DualSense HID input report (USB or Bluetooth).
    pub fn from_sony_report(pid: u16, report: &[u8]) -> Option<Self> {
        let is_dualsense = matches!(pid, DUALSENSE_PID | DUALSENSE_EDGE_PID);
        let id = *report.first()?;
        let (hat_idx, shoulder_idx) = if is_dualsense {
            match id {
                0x01 => (8, 9),  // DualSense USB
                0x31 => (9, 10), // DualSense Bluetooth
                _ => return None,
            }
        } else {
            match id {
                0x01 => (5, 6), // DS4 USB
                0x11 => (7, 8), // DS4 Bluetooth
                _ => return None,
            }
        };
        let hat = *report.get(hat_idx)?;
        let shoulder = *report.get(shoulder_idx)?;
        Some(Self::from_sony_bytes(hat, shoulder))
    }

    pub fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn bits(self) -> u16 {
        self.0
    }
}

const ALL_BUTTONS: [(u16, ControllerButton, bool); 11] = [
    (ButtonMask::UP, ControllerButton::DpadUp, true),
    (ButtonMask::DOWN, ControllerButton::DpadDown, true),
    (ButtonMask::LEFT, ControllerButton::DpadLeft, true),
    (ButtonMask::RIGHT, ControllerButton::DpadRight, true),
    (ButtonMask::CROSS, ControllerButton::Cross, false),
    (ButtonMask::SQUARE, ControllerButton::Square, false),
    (ButtonMask::TRIANGLE, ControllerButton::Triangle, false),
    (ButtonMask::CIRCLE, ControllerButton::Circle, false),
    (ButtonMask::L1, ControllerButton::L1, false),
    (ButtonMask::R1, ControllerButton::R1, false),
    (ButtonMask::L3, ControllerButton::L3, false),
];

#[derive(Default)]
struct EdgeDetector {
    prev: u16,
    prev_combo: bool,
    next_repeat: [Option<Instant>; 11],
}

impl EdgeDetector {
    fn update_combo_only(&mut self, mask: ButtonMask, out: &mut Vec<ControllerButton>) {
        let cur = mask.bits();
        let combo_down = (cur & ButtonMask::R3 != 0) && (cur & (ButtonMask::LEFT | ButtonMask::RIGHT) != 0);
        if combo_down && !self.prev_combo {
            out.push(ControllerButton::ToggleHistoryCombo);
        }
        self.prev_combo = combo_down;
        self.prev = cur;
        self.next_repeat = [None; 11];
    }

    fn update(&mut self, mask: ButtonMask, now: Instant, out: &mut Vec<ControllerButton>) {
        let cur = mask.bits();
        let r3_held = cur & ButtonMask::R3 != 0;
        let combo_down = r3_held && (cur & (ButtonMask::LEFT | ButtonMask::RIGHT) != 0);
        if combo_down && !self.prev_combo {
            out.push(ControllerButton::ToggleHistoryCombo);
        }
        self.prev_combo = combo_down;

        for (i, &(bit, btn, repeatable)) in ALL_BUTTONS.iter().enumerate() {
            // Suppress D-Pad Left/Right while R3 is held so the open/close combo never switches tabs.
            if r3_held && matches!(bit, ButtonMask::LEFT | ButtonMask::RIGHT) {
                self.next_repeat[i] = None;
                continue;
            }
            let down = cur & bit != 0;
            let was_down = self.prev & bit != 0;
            if down && !was_down {
                out.push(btn);
                if repeatable {
                    self.next_repeat[i] = Some(now + REPEAT_INITIAL_DELAY);
                }
            } else if down && repeatable {
                if let Some(due) = self.next_repeat[i] {
                    if now >= due {
                        out.push(btn);
                        self.next_repeat[i] = Some(now + REPEAT_INTERVAL);
                    }
                }
            } else if !down {
                self.next_repeat[i] = None;
            }
        }
        self.prev = cur;
    }
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct XInputGamepad {
    w_buttons: u16,
    b_left_trigger: u8,
    b_right_trigger: u8,
    s_thumb_lx: i16,
    s_thumb_ly: i16,
    s_thumb_rx: i16,
    s_thumb_ry: i16,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct XInputState {
    dw_packet_number: u32,
    gamepad: XInputGamepad,
}

type XInputGetStateFn = unsafe extern "system" fn(u32, *mut XInputState) -> u32;

struct XInputReader {
    get_state: XInputGetStateFn,
}

impl XInputReader {
    fn load() -> Option<Self> {
        use windows::core::w;
        use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
        for dll in [w!("xinput1_4.dll"), w!("xinput9_1_0.dll")] {
            let Ok(module) = (unsafe { LoadLibraryW(dll) }) else {
                continue;
            };
            if let Some(proc) =
                unsafe { GetProcAddress(module, windows::core::s!("XInputGetState")) }
            {
                let get_state: XInputGetStateFn = unsafe { std::mem::transmute(proc) };
                return Some(Self { get_state });
            }
        }
        None
    }

    fn poll(&self) -> ButtonMask {
        let mut combined = ButtonMask::default();
        for user in 0..4u32 {
            let mut state = XInputState::default();
            if unsafe { (self.get_state)(user, &mut state) } == 0 {
                combined = combined.or(ButtonMask::from_xinput(state.gamepad.w_buttons));
            }
        }
        combined
    }
}

#[cfg(windows)]
mod hid {
    use super::{ButtonMask, DS4_PID_V1, DS4_PID_V2, DUALSENSE_EDGE_PID, DUALSENSE_PID, SONY_VID};
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct SpDeviceInterfaceData {
        cb_size: u32,
        interface_class_guid: Guid,
        flags: u32,
        reserved: usize,
    }

    #[repr(C)]
    struct HiddAttributes {
        size: u32,
        vendor_id: u16,
        product_id: u16,
        version_number: u16,
    }

    const DIGCF_PRESENT: u32 = 0x02;
    const DIGCF_DEVICEINTERFACE: u32 = 0x10;
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_SHARE_READ: u32 = 0x01;
    const FILE_SHARE_WRITE: u32 = 0x02;
    const OPEN_EXISTING: u32 = 3;
    const INVALID_HANDLE: isize = -1;

    #[link(name = "hid")]
    extern "system" {
        fn HidD_GetHidGuid(hid_guid: *mut Guid);
        fn HidD_GetAttributes(handle: *mut c_void, attrs: *mut HiddAttributes) -> i32;
        fn HidD_GetInputReport(handle: *mut c_void, buf: *mut c_void, len: u32) -> i32;
    }

    #[link(name = "setupapi")]
    extern "system" {
        fn SetupDiGetClassDevsW(
            class_guid: *const Guid,
            enumerator: *const u16,
            hwnd_parent: *mut c_void,
            flags: u32,
        ) -> *mut c_void;
        fn SetupDiEnumDeviceInterfaces(
            info_set: *mut c_void,
            dev_info_data: *mut c_void,
            interface_class_guid: *const Guid,
            member_index: u32,
            interface_data: *mut SpDeviceInterfaceData,
        ) -> i32;
        fn SetupDiGetDeviceInterfaceDetailW(
            info_set: *mut c_void,
            interface_data: *mut SpDeviceInterfaceData,
            detail_data: *mut u8,
            detail_data_size: u32,
            required_size: *mut u32,
            dev_info_data: *mut c_void,
        ) -> i32;
        fn SetupDiDestroyDeviceInfoList(info_set: *mut c_void) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security: *mut c_void,
            creation: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    struct OpenPad {
        handle: *mut c_void,
        pid: u16,
    }

    unsafe impl Send for OpenPad {}

    impl Drop for OpenPad {
        fn drop(&mut self) {
            unsafe {
                if !self.handle.is_null() && self.handle as isize != INVALID_HANDLE {
                    CloseHandle(self.handle);
                }
            }
        }
    }

    pub struct SonyHidReader {
        pads: Vec<OpenPad>,
        last_scan: std::time::Instant,
    }

    impl SonyHidReader {
        pub fn new() -> Self {
            Self {
                pads: Vec::new(),
                last_scan: std::time::Instant::now() - std::time::Duration::from_secs(10),
            }
        }

        fn rescan(&mut self) {
            self.pads.clear();
            self.last_scan = std::time::Instant::now();
            unsafe {
                let mut guid = Guid {
                    data1: 0,
                    data2: 0,
                    data3: 0,
                    data4: [0; 8],
                };
                HidD_GetHidGuid(&mut guid);
                let set = SetupDiGetClassDevsW(
                    &guid,
                    null(),
                    null_mut(),
                    DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
                );
                if set.is_null() || set as isize == INVALID_HANDLE {
                    return;
                }
                let mut idx = 0u32;
                loop {
                    let mut if_data = SpDeviceInterfaceData {
                        cb_size: std::mem::size_of::<SpDeviceInterfaceData>() as u32,
                        interface_class_guid: guid,
                        flags: 0,
                        reserved: 0,
                    };
                    if SetupDiEnumDeviceInterfaces(set, null_mut(), &guid, idx, &mut if_data) == 0 {
                        break;
                    }
                    idx += 1;
                    let mut req = 0u32;
                    let _ = SetupDiGetDeviceInterfaceDetailW(
                        set,
                        &mut if_data,
                        null_mut(),
                        0,
                        &mut req,
                        null_mut(),
                    );
                    if !(8..=2048).contains(&req) {
                        continue;
                    }
                    let mut buf = vec![0u8; req as usize];
                    // Windows x64 SP_DEVICE_INTERFACE_DETAIL_DATA_W cbSize == 8.
                    buf[0..4].copy_from_slice(&8u32.to_le_bytes());
                    if SetupDiGetDeviceInterfaceDetailW(
                        set,
                        &mut if_data,
                        buf.as_mut_ptr(),
                        req,
                        null_mut(),
                        null_mut(),
                    ) == 0
                    {
                        continue;
                    }
                    let path_ptr = buf.as_ptr().add(4) as *const u16;
                    let handle = CreateFileW(
                        path_ptr,
                        GENERIC_READ,
                        FILE_SHARE_READ | FILE_SHARE_WRITE,
                        null_mut(),
                        OPEN_EXISTING,
                        0,
                        null_mut(),
                    );
                    if handle.is_null() || handle as isize == INVALID_HANDLE {
                        continue;
                    }
                    let mut attrs = HiddAttributes {
                        size: std::mem::size_of::<HiddAttributes>() as u32,
                        vendor_id: 0,
                        product_id: 0,
                        version_number: 0,
                    };
                    let ok = HidD_GetAttributes(handle, &mut attrs) != 0
                        && attrs.vendor_id == SONY_VID
                        && matches!(
                            attrs.product_id,
                            DS4_PID_V1 | DS4_PID_V2 | DUALSENSE_PID | DUALSENSE_EDGE_PID
                        );
                    if ok {
                        self.pads.push(OpenPad {
                            handle,
                            pid: attrs.product_id,
                        });
                    } else {
                        CloseHandle(handle);
                    }
                }
                SetupDiDestroyDeviceInfoList(set);
            }
        }

        pub fn poll(&mut self) -> ButtonMask {
            if self.pads.is_empty() && self.last_scan.elapsed() >= std::time::Duration::from_secs(3)
            {
                self.rescan();
            }
            let mut combined = ButtonMask::default();
            let mut keep = Vec::with_capacity(self.pads.len());
            for pad in self.pads.drain(..) {
                let mut alive = false;
                // Try USB report ID 0x01 first, then Bluetooth (0x31 DualSense / 0x11 DS4).
                let bt_id = if matches!(pad.pid, DUALSENSE_PID | DUALSENSE_EDGE_PID) {
                    0x31u8
                } else {
                    0x11u8
                };
                for report_id in [0x01u8, bt_id] {
                    let mut buf = [0u8; 78];
                    buf[0] = report_id;
                    if unsafe { HidD_GetInputReport(pad.handle, buf.as_mut_ptr().cast(), 64) } != 0
                    {
                        alive = true;
                        if let Some(m) = ButtonMask::from_sony_report(pad.pid, &buf) {
                            combined = combined.or(m);
                        }
                        break;
                    }
                }
                if alive {
                    keep.push(pad);
                }
            }
            self.pads = keep;
            combined
        }
    }
}

struct Shared {
    panel_open: AtomicBool,
    stop: AtomicBool,
    queue: Mutex<Vec<ControllerButton>>,
}

struct ControllerState {
    shared: Arc<Shared>,
    handle: Option<JoinHandle<()>>,
}

static CONTROLLER: Mutex<Option<ControllerState>> = Mutex::new(None);

pub fn attach() {
    let mut guard = CONTROLLER.lock();
    if guard.is_some() {
        return;
    }
    let shared = Arc::new(Shared {
        panel_open: AtomicBool::new(false),
        stop: AtomicBool::new(false),
        queue: Mutex::new(Vec::new()),
    });
    let worker_shared = Arc::clone(&shared);
    let handle = thread::Builder::new()
        .name("leonida-pad".into())
        .spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let xinput = XInputReader::load();
                let mut sony = hid::SonyHidReader::new();
                let mut detector = EdgeDetector::default();
                let mut pressed = Vec::new();
                while !worker_shared.stop.load(Ordering::Acquire) {
                    let is_open = worker_shared.panel_open.load(Ordering::Acquire);
                    let mut mask = ButtonMask::default();
                    if let Some(ref x) = xinput {
                        mask = mask.or(x.poll());
                    }
                    mask = mask.or(sony.poll());
                    pressed.clear();
                    if is_open {
                        detector.update(mask, Instant::now(), &mut pressed);
                    } else {
                        detector.update_combo_only(mask, &mut pressed);
                    }
                    if !pressed.is_empty() {
                        let mut q = worker_shared.queue.lock();
                        if q.len() < 32 {
                            q.extend(pressed.iter().copied());
                        }
                    }
                    thread::sleep(if is_open {
                        POLL_INTERVAL_OPEN
                    } else {
                        POLL_INTERVAL_CLOSED
                    });
                }
            }));
        })
        .ok();
    *guard = Some(ControllerState { shared, handle });
}

pub fn detach() {
    let state = CONTROLLER.lock().take();
    if let Some(mut s) = state {
        s.shared.stop.store(true, Ordering::Release);
        if let Some(h) = s.handle.take() {
            let _ = h.join();
        }
    }
}

pub fn set_panel_open(open: bool) {
    if let Some(state) = CONTROLLER.lock().as_ref() {
        let was = state.shared.panel_open.swap(open, Ordering::AcqRel);
        if was && !open {
            // Preserve any pending ToggleHistoryCombo while clearing stray nav buttons.
            state
                .shared
                .queue
                .lock()
                .retain(|b| *b == ControllerButton::ToggleHistoryCombo);
        }
    }
}

pub fn take() -> Vec<ControllerButton> {
    let guard = CONTROLLER.lock();
    let Some(state) = guard.as_ref() else {
        return Vec::new();
    };
    let mut q = state.shared.queue.lock();
    if q.is_empty() {
        Vec::new()
    } else {
        std::mem::take(&mut *q)
    }
}

// Keep unused import clean across platforms.
#[allow(dead_code)]
const _UNUSED: *const c_void = std::ptr::null();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_xinput_and_sony_reports() {
        let x = ButtonMask::from_xinput(XINPUT_DPAD_DOWN | XINPUT_A | XINPUT_RB);
        assert_eq!(
            x.bits(),
            ButtonMask::DOWN | ButtonMask::CROSS | ButtonMask::R1
        );

        let mut ds4_usb = [0u8; 64];
        ds4_usb[0] = 0x01;
        ds4_usb[5] = 0x20 | 0x02; // Cross + Dpad Right
        ds4_usb[6] = 0x01; // L1
        let m = ButtonMask::from_sony_report(DS4_PID_V2, &ds4_usb).unwrap();
        assert_eq!(
            m.bits(),
            ButtonMask::CROSS | ButtonMask::RIGHT | ButtonMask::L1
        );

        let mut ds_usb = [0u8; 64];
        ds_usb[0] = 0x01;
        ds_usb[8] = 0x40 | 0x04; // Circle + Dpad Down
        ds_usb[9] = 0x02; // R1
        let m = ButtonMask::from_sony_report(DUALSENSE_PID, &ds_usb).unwrap();
        assert_eq!(
            m.bits(),
            ButtonMask::CIRCLE | ButtonMask::DOWN | ButtonMask::R1
        );

        let mut ds_bt = [0u8; 78];
        ds_bt[0] = 0x31;
        ds_bt[9] = 0x10 | 0x06; // Square + Dpad Left
        let m = ButtonMask::from_sony_report(DUALSENSE_EDGE_PID, &ds_bt).unwrap();
        assert_eq!(m.bits(), ButtonMask::SQUARE | ButtonMask::LEFT);

        // Triangle, L3, R3 on XInput.
        let x2 = ButtonMask::from_xinput(XINPUT_Y | XINPUT_LEFT_THUMB | XINPUT_RIGHT_THUMB);
        assert_eq!(
            x2.bits(),
            ButtonMask::TRIANGLE | ButtonMask::L3 | ButtonMask::R3
        );

        // Triangle, L3, R3 on DS4 USB.
        let mut ds4_t = [0u8; 64];
        ds4_t[0] = 0x01;
        ds4_t[5] = 0x80 | 0x0F; // Triangle, neutral hat
        ds4_t[6] = 0xC0; // L3 + R3
        let m = ButtonMask::from_sony_report(DS4_PID_V1, &ds4_t).unwrap();
        assert_eq!(
            m.bits(),
            ButtonMask::TRIANGLE | ButtonMask::L3 | ButtonMask::R3
        );

        // Triangle, L3, R3 on DualSense USB & Bluetooth.
        let mut ds_usb_t = [0u8; 64];
        ds_usb_t[0] = 0x01;
        ds_usb_t[8] = 0x80 | 0x0F;
        ds_usb_t[9] = 0x40; // L3
        assert_eq!(
            ButtonMask::from_sony_report(DUALSENSE_PID, &ds_usb_t)
                .unwrap()
                .bits(),
            ButtonMask::TRIANGLE | ButtonMask::L3
        );

        let mut ds_bt_t = [0u8; 78];
        ds_bt_t[0] = 0x31;
        ds_bt_t[9] = 0x80 | 0x06; // Triangle + Dpad Left
        ds_bt_t[10] = 0x80; // R3
        assert_eq!(
            ButtonMask::from_sony_report(DUALSENSE_EDGE_PID, &ds_bt_t)
                .unwrap()
                .bits(),
            ButtonMask::TRIANGLE | ButtonMask::LEFT | ButtonMask::R3
        );
    }

    #[test]
    fn r3_dpad_combo_edge_triggers_open_and_closed_without_stray_dpad() {
        let mut det = EdgeDetector::default();
        let t0 = Instant::now();
        let mut out = Vec::new();

        // While closed, D-Pad alone produces nothing.
        det.update_combo_only(ButtonMask(ButtonMask::LEFT), &mut out);
        assert!(out.is_empty());

        // R3 + D-Pad Left while closed fires ToggleHistoryCombo once.
        det.update_combo_only(ButtonMask(ButtonMask::R3 | ButtonMask::LEFT), &mut out);
        assert_eq!(out, vec![ControllerButton::ToggleHistoryCombo]);

        // Holding does not repeat.
        out.clear();
        det.update_combo_only(ButtonMask(ButtonMask::R3 | ButtonMask::LEFT), &mut out);
        assert!(out.is_empty());

        // Releasing resets combo edge; R3 + D-Pad Right while open fires combo and suppresses DpadRight.
        det.update_combo_only(ButtonMask(0), &mut out);
        det.update(ButtonMask(ButtonMask::R3 | ButtonMask::RIGHT), t0, &mut out);
        assert_eq!(out, vec![ControllerButton::ToggleHistoryCombo]);
    }

    #[test]
    fn edge_detector_fires_once_and_repeats_dpad() {
        let mut det = EdgeDetector::default();
        let t0 = Instant::now();
        let mut out = Vec::new();
        det.update(
            ButtonMask(ButtonMask::DOWN | ButtonMask::CROSS),
            t0,
            &mut out,
        );
        assert_eq!(
            out,
            vec![ControllerButton::DpadDown, ControllerButton::Cross]
        );

        out.clear();
        det.update(
            ButtonMask(ButtonMask::DOWN | ButtonMask::CROSS),
            t0 + Duration::from_millis(100),
            &mut out,
        );
        assert!(out.is_empty());

        det.update(
            ButtonMask(ButtonMask::DOWN | ButtonMask::CROSS),
            t0 + REPEAT_INITIAL_DELAY + Duration::from_millis(5),
            &mut out,
        );
        assert_eq!(out, vec![ControllerButton::DpadDown]);
    }
}
