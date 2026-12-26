use crate::{
    discovery::{self, Installation},
    install::{self, Maintenance},
    library::{self, Plan},
};
use anyhow::{Context, Result};
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    thread,
};
use windows::{
    core::{w, HRESULT, HSTRING, PCWSTR},
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND, LPARAM, S_FALSE, S_OK, WPARAM},
        System::Com::*,
        UI::{
            Controls::*,
            HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
            Shell::*,
            WindowsAndMessaging::{MessageBoxW, SendMessageW, MB_ICONERROR},
        },
    },
};

#[derive(Default)]
struct Progress {
    done: AtomicBool,
    message: Mutex<Option<(String, Option<usize>)>>,
}

fn status(line: &str) -> Option<(String, Option<usize>)> {
    if line == "[verify]" {
        return Some(("Checking all four subtitle channels".to_owned(), None));
    }
    if line.starts_with("[extract] ") {
        return Some(("Extracting the subtitle library".to_owned(), None));
    }
    let mut values = line
        .strip_prefix("[download] ")?
        .split_ascii_whitespace()
        .map(|value| value.parse::<usize>().ok());
    let received = values.next()??;
    let total = values.next()??;
    let local = values.next()??;
    let rate = values.next()??;
    let retries = values.next()??;
    let ready = received.checked_add(local)?;
    if total == 0 || ready > total {
        return None;
    }
    let percent = ready.checked_mul(100)? / total;
    let mib = |bytes: usize| bytes as f64 / 1048576.0;
    let mut text = format!(
        "Preparing subtitles   {percent}%   {:.1} / {:.1} MiB",
        mib(ready),
        mib(total)
    );
    if local > 0 {
        text.push_str(&format!("   {:.1} MiB reused", mib(local)));
    }
    if received > 0 {
        text.push_str(&format!("\nAverage speed {:.2} MiB/s", mib(rate)));
    } else if ready < total {
        text.push_str("\nChecking local files or connecting to GitHub");
    }
    if retries > 0 {
        text.push_str(&format!("   Retries {retries}"));
    }
    Some((text, Some(percent)))
}

fn dialog(
    title: &str,
    text: &str,
    choices: &[&str],
    busy: Option<&Progress>,
) -> Result<Option<usize>> {
    let title = HSTRING::from(title);
    let text = HSTRING::from(text);
    let labels = choices
        .iter()
        .map(|s| HSTRING::from(*s))
        .collect::<Vec<_>>();
    let buttons = labels
        .iter()
        .enumerate()
        .map(|(i, label)| TASKDIALOG_BUTTON {
            nButtonID: 100 + i as i32,
            pszButtonText: PCWSTR(label.as_ptr()),
        })
        .collect::<Vec<_>>();
    let mut cfg = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        pszWindowTitle: w!("LeonidaSub Setup"),
        pszMainInstruction: PCWSTR(title.as_ptr()),
        pszContent: PCWSTR(text.as_ptr()),
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_CAN_BE_MINIMIZED,
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        cxWidth: 310,
        ..Default::default()
    };
    if let Some(done) = busy {
        cfg.dwFlags = TDF_CALLBACK_TIMER | TDF_CAN_BE_MINIMIZED | TDF_SHOW_MARQUEE_PROGRESS_BAR;
        cfg.pfCallback = Some(progress);
        cfg.lpCallbackData = std::ptr::from_ref(done) as isize;
    } else if buttons.len() > 1 {
        cfg.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_CAN_BE_MINIMIZED | TDF_USE_COMMAND_LINKS;
        cfg.dwCommonButtons = TDCBF_CANCEL_BUTTON;
    }
    let mut id = 0;
    unsafe {
        TaskDialogIndirect(&cfg, Some(&mut id), None, None)?;
    }
    Ok((id >= 100).then_some((id - 100) as usize))
}

unsafe extern "system" fn progress(
    window: HWND,
    msg: TASKDIALOG_NOTIFICATIONS,
    _: WPARAM,
    _: LPARAM,
    data: isize,
) -> HRESULT {
    let state = &*(data as *const Progress);
    match msg {
        TDN_CREATED => {
            SendMessageW(window, TDM_ENABLE_BUTTON.0 as u32, WPARAM(100), LPARAM(0));
            SendMessageW(
                window,
                TDM_SET_PROGRESS_BAR_MARQUEE.0 as u32,
                WPARAM(1),
                LPARAM(35),
            );
        }
        TDN_TIMER if state.done.load(Ordering::Acquire) => {
            SendMessageW(window, TDM_ENABLE_BUTTON.0 as u32, WPARAM(100), LPARAM(1));
            SendMessageW(window, TDM_CLICK_BUTTON.0 as u32, WPARAM(100), LPARAM(0));
        }
        TDN_TIMER => {
            let next = state.message.lock().unwrap().take();
            if let Some((text, percent)) = next {
                let busy = WPARAM(usize::from(percent.is_none()));
                SendMessageW(
                    window,
                    TDM_SET_MARQUEE_PROGRESS_BAR.0 as u32,
                    busy,
                    LPARAM(0),
                );
                SendMessageW(
                    window,
                    TDM_SET_PROGRESS_BAR_MARQUEE.0 as u32,
                    busy,
                    LPARAM(35),
                );
                if let Some(value) = percent {
                    SendMessageW(
                        window,
                        TDM_SET_PROGRESS_BAR_POS.0 as u32,
                        WPARAM(value),
                        LPARAM(0),
                    );
                }
                let text = HSTRING::from(text);
                SendMessageW(
                    window,
                    TDM_SET_ELEMENT_TEXT.0 as u32,
                    WPARAM(TDE_CONTENT.0 as usize),
                    LPARAM(text.as_ptr() as isize),
                );
            }
        }
        TDN_BUTTON_CLICKED if !state.done.load(Ordering::Acquire) => return S_FALSE,
        _ => (),
    }
    S_OK
}

fn pick(title: &str) -> Result<Option<PathBuf>> {
    unsafe {
        let picker: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        picker.SetTitle(&HSTRING::from(title))?;
        picker.SetOptions(
            FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_DONTADDTORECENT,
        )?;
        match picker.Show(None) {
            Ok(()) => (),
            Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let path = picker.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let dir = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.as_ptr().cast()));
        Ok(Some(dir))
    }
}

pub fn error(message: &str) {
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            w!("LeonidaSub Setup failed"),
            MB_ICONERROR,
        );
    }
}

fn choose(mut folder: Option<PathBuf>) -> Result<Option<Installation>> {
    loop {
        let found = discovery::discover(folder.as_deref());
        let detail = match found {
            Ok(mut candidates) if candidates.len() == 1 => return Ok(candidates.pop()),
            Ok(mut candidates) if !candidates.is_empty() => {
                let mut options = candidates
                    .iter()
                    .map(|c| c.mods.display().to_string())
                    .collect::<Vec<_>>();
                options.push("Choose another folder".to_owned());
                let labels = options.iter().map(String::as_str).collect::<Vec<_>>();
                match dialog(
                    "Choose your active ViceHook",
                    "Choose the folder used to start your game.",
                    &labels,
                    None,
                )? {
                    None => return Ok(None),
                    Some(i) if i < candidates.len() => return Ok(Some(candidates.remove(i))),
                    _ => String::new(),
                }
            }
            Err(e) => format!("{e:#}"),
            _ => "No compatible ViceHook.dll was found.".to_string(),
        };
        if !detail.is_empty()
            && dialog(
                "ViceHook is required",
                &format!(
                    "{detail}\n\nInstall ViceHook for your compatibility layer first.\nhttps://github.com/0x000NULL/vicehook#install"
                ),
                &["Choose a game or mods folder", "Exit"],
                None,
            )? != Some(0)
        {
            return Ok(None);
        }
        folder = pick("Choose the game, compatibility layer or folder containing ViceHook.dll")?;
        if folder.is_none() {
            return Ok(None);
        }
    }
}

fn action(plan: &Plan) -> &'static str {
    match plan.action() {
        "reuse" => "Reuse all four installed subtitle channels.",
        "extract" => "Install all four subtitle channels offline.",
        _ => "Place the original LocalizationPlus 2026.12.7 ZIPs beside Setup to reuse them. Up to 165 MiB to download. Allow 3 GiB on disk.",
    }
}

fn run_install(target: &Installation, plan: &Plan) -> Result<()> {
    let progress = Progress::default();
    thread::scope(|scope| -> Result<()> {
        let worker = scope.spawn(|| {
            let result = install::install(target, plan, |line| {
                if let Some(message) = status(line) {
                    *progress.message.lock().unwrap() = Some(message);
                }
            });
            progress.done.store(true, Ordering::Release);
            result
        });
        dialog(
            "Installing LeonidaSub",
            action(plan),
            &["Please wait"],
            Some(&progress),
        )?;
        worker
            .join()
            .ok()
            .context("Installer worker thread exited unexpectedly")??;
        Ok(())
    })?;
    dialog(
        "Installation complete",
        "In single player, press End to preview your layout. Press it again to return to the game.",
        &["Done"],
        None,
    )?;
    Ok(())
}

fn maintenance(target: &Installation, op: Maintenance) -> Result<bool> {
    let plan = install::maintain(target, op, true, false)?;
    let custom = plan["custom"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let repair = op == Maintenance::Repair;
    let mut body = format!(
        "{}\n\nYour settings, subtitles and other plugins stay in place.",
        target.mods.display()
    );
    let button = if repair && !custom.is_empty() {
        body.push_str(
            "\n\nSave these edits under LeonidaSub before restoring the packaged files.\n",
        );
        body.push_str(&custom);
        "Save changes and repair"
    } else if repair {
        "Repair program files"
    } else {
        if !custom.is_empty() {
            body.push_str("\n\nThese modified files will remain installed.\n");
            body.push_str(&custom);
        }
        "Remove verified program files"
    };
    let title = if repair {
        "Repair offline"
    } else {
        "Uninstall LeonidaSub"
    };
    if dialog(title, &body, &["Back", button], None)? != Some(1) {
        return Ok(false);
    }
    let result = install::maintain(target, op, false, repair && !custom.is_empty())?;
    let mut detail = "Your settings and subtitles were preserved.".to_owned();
    if let Some(path) = result["saved"].as_str() {
        detail.push_str("\nOriginal files saved in\n");
        detail.push_str(path);
    }
    if !repair && !custom.is_empty() {
        detail.push_str("\nReview the edited files still in the mods folder.\n");
        detail.push_str(&custom);
    }
    dialog(
        if repair {
            "Repair complete"
        } else {
            "Verified files removed"
        },
        &detail,
        &["Done"],
        None,
    )?;
    Ok(true)
}

pub fn run(folder: Option<PathBuf>) -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }
    let Some(mut target) = choose(folder)? else {
        return Ok(());
    };
    let mut manual = None;
    let mut offer = true;
    loop {
        if offer && install::detected(&target.mods) {
            let description = format!(
                "{}\nRepair and uninstall keep your settings and subtitles.",
                target.mods.display()
            );
            match dialog(
                &format!("LeonidaSub {}", crate::VERSION),
                &description,
                &[
                    "Install or update",
                    "Repair offline",
                    "Uninstall",
                    "Change mods folder",
                ],
                None,
            )? {
                Some(0) => offer = false,
                Some(id @ (1 | 2)) => {
                    if maintenance(
                        &target,
                        if id == 1 {
                            Maintenance::Repair
                        } else {
                            Maintenance::Uninstall
                        },
                    )? {
                        return Ok(());
                    }
                    continue;
                }
                Some(3) => {
                    if let Some(dir) = pick("Choose a mods folder")? {
                        if let Some(next) = choose(Some(dir))? {
                            target = next;
                            manual = None;
                        }
                    }
                    continue;
                }
                _ => return Ok(()),
            }
        }
        let plan = match library::plan(&target, manual.as_deref()) {
            Ok(plan) => plan,
            Err(e) if manual.is_some() => {
                error(&format!("{e:#}"));
                manual = None;
                continue;
            }
            Err(e) => return Err(e),
        };
        let mut details = String::new();
        if let Some(game) = &target.game {
            details.push_str(&format!("Game    {}\n", game.display()));
        }
        details.push_str(&format!(
            "Mods    {}\nLibrary {}\n\n{}",
            target.mods.display(),
            plan.db.display(),
            action(&plan)
        ));
        if plan.original.is_some() {
            details.push_str(if plan.redirect {
                "\nSave a copy of your settings and change only the library path."
            } else {
                "\nKeep existing settings."
            });
        }
        let heading = format!("Install LeonidaSub {}", crate::VERSION);
        match dialog(
            &heading,
            &details,
            &["Install", "Change mods folder", "Choose a library"],
            None,
        )? {
            Some(0) => return run_install(&target, &plan),
            Some(1) => {
                if let Some(path) =
                    pick("Choose the game, compatibility layer or folder containing ViceHook.dll")?
                {
                    if let Some(chosen) = choose(Some(path))? {
                        target = chosen;
                        offer = true;
                        manual = None;
                    }
                }
            }
            Some(2) => {
                if let Some(path) = pick("Choose a folder containing music, radio, npc and police")?
                {
                    manual = Some(path);
                }
            }
            _ => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::status;

    #[test]
    fn progress_counts_local_bytes_separately() {
        let (initial, _) = status("[download] 0 4194304 0 0 0").unwrap();
        assert!(initial.contains("Checking local files"));
        let (cached, position) = status("[download] 0 4194304 4194304 0 0").unwrap();
        assert_eq!(position, Some(100));
        assert!(!cached.contains("connecting"));
        assert!(cached.contains("4.0 MiB reused"));
        let (text, position) = status("[download] 1048576 4194304 2097152 524288 1").unwrap();
        assert_eq!(position, Some(75));
        assert!(text.contains("2.0 MiB reused"));
        assert!(text.contains("0.50 MiB/s"));
        assert!(text.contains("Retries 1"));
        assert_eq!(status("[verify]").unwrap().1, None);
        assert!(status("[download] 3 2 1 0 0").is_none());
        assert!(status("[download] 0 0 0 0 0").is_none());
        assert!(status("[download] missing").is_none());
    }
}
