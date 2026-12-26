//! Windows UTF-16 clipboard copy and optional `LeonidaSub.dialogue.txt` session log writer.

use leonida_core::history::CompletedLogLine;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::SystemInformation::GetLocalTime;

const CF_UNICODETEXT: u32 = 13;

pub fn copy_to_clipboard_utf16(text: &str) -> bool {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = GlobalFree(hmem);
            let _ = CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr.cast::<u16>(), wide.len());
        let _ = GlobalUnlock(hmem);
        if SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).is_err() {
            let _ = GlobalFree(hmem);
            let _ = CloseClipboard();
            return false;
        }
        let _ = CloseClipboard();
        true
    }
}

pub struct DialogueFileLogger {
    path: PathBuf,
}

impl DialogueFileLogger {
    pub fn new(asi_dir: &std::path::Path) -> Self {
        Self {
            path: asi_dir.join("LeonidaSub.dialogue.txt"),
        }
    }

    pub fn append(&self, lines: &[CompletedLogLine]) {
        if lines.is_empty() {
            return;
        }
        let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        else {
            return;
        };
        let st = unsafe { GetLocalTime() };
        for line in lines {
            let _ = write!(
                file,
                "[{:04}-{:02}-{:02} {:02}:{:02}:{:02}] [{}] {}: {}\r\n",
                st.wYear,
                st.wMonth,
                st.wDay,
                st.wHour,
                st.wMinute,
                st.wSecond,
                line.channel_label,
                line.speaker_label,
                line.text
            );
        }
        let _ = file.flush();
    }
}
