#![windows_subsystem = "windows"]

mod discovery;
mod install;
mod library;
#[path = "../../leonida-pack/src/program.rs"]
mod program;
mod ui;

use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{env, fs::File, path::PathBuf, process::ExitCode};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn command(args: Vec<std::ffi::OsString>) -> Result<Value> {
    let mut folder = None;
    let mut db = None;
    let mut check = false;
    let mut operation = None;
    let mut save = false;
    let mut silent = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--version") => {
                return Ok(json!({"version":VERSION,"offline":!library::BUNDLE.is_empty()}))
            }
            Some("--dir") if folder.is_none() => {
                folder = Some(PathBuf::from(args.next().context("Missing mods folder")?))
            }
            Some("--db") if db.is_none() => {
                db = Some(PathBuf::from(
                    args.next().context("Missing subtitle library folder")?,
                ))
            }
            Some("--check") if !check => check = true,
            Some("--repair") if operation.is_none() => {
                operation = Some(install::Maintenance::Repair)
            }
            Some("--uninstall") if operation.is_none() => {
                operation = Some(install::Maintenance::Uninstall)
            }
            Some("--save-changes") if !save => save = true,
            Some("--silent") if !silent => silent = true,
            _ => bail!("Unknown or duplicate argument: {}", arg.to_string_lossy()),
        }
    }
    ensure!(
        silent || check,
        "Use --silent for command-line install, or --check to inspect a folder"
    );
    ensure!(
        !save || operation == Some(install::Maintenance::Repair),
        "--save-changes can only be used with --repair"
    );
    ensure!(
        operation.is_none() || (folder.is_some() && db.is_none()),
        "Repair and uninstall require --dir <mods folder> without --db"
    );
    if operation == Some(install::Maintenance::Uninstall) {
        if let Some(root) = folder.as_deref() {
            if let Some(target) = discovery::orphan(root)? {
                return install::maintain(&target, install::Maintenance::Uninstall, check, false);
            }
        }
    }
    let mut found = discovery::discover(folder.as_deref())?;
    ensure!(
        !found.is_empty(),
        "Install ViceHook first, or pass --dir <mods folder>"
    );
    ensure!(
        found.len() == 1,
        "Multiple ViceHook folders found; specify one with --dir: {}",
        found
            .iter()
            .map(|t| t.mods.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let target = found.remove(0);
    if let Some(op) = operation {
        return install::maintain(&target, op, check, save);
    }
    install::preflight(&target)?;
    let plan = library::plan(&target, db.as_deref())?;
    let tracks = if check {
        plan.tracks
    } else {
        Some(install::install(&target, &plan, |_| {})?)
    };
    let plugin = target.mods.join("LeonidaSub.asi");
    let installed = if plugin.is_file() {
        Some(program::digest(&plugin)?)
    } else {
        None
    };
    Ok(
        json!({"ok":true,"plugin_sha256":installed, "version":VERSION, "mods":target.mods, "game":target.game,
        "db":plan.db, "action":plan.action(), "check":check, "tracks":tracks}),
    )
}

fn main() -> ExitCode {
    let mut args: Vec<_> = env::args_os().skip(1).collect();
    if args.is_empty() || (args.len() == 3 && args[0] == "--gui" && args[1] == "--dir") {
        return match ui::run(args.get(2).map(PathBuf::from)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                ui::error(&format!("{e:#}"));
                ExitCode::FAILURE
            }
        };
    }
    let report = if let Some(i) = args.iter().position(|a| a == "--report") {
        args.remove(i);
        let Some(path) = args.get(i) else {
            return ExitCode::FAILURE;
        };
        let Ok(file) = File::create_new(path) else {
            return ExitCode::FAILURE;
        };
        args.remove(i);
        Some(file)
    } else {
        None
    };
    let (status, data) = match command(args) {
        Ok(data) => (ExitCode::SUCCESS, data),
        Err(e) => (
            ExitCode::FAILURE,
            json!({"ok":false,"version":VERSION,"error":format!("{e:#}")}),
        ),
    };
    if let Some(file) = report {
        if serde_json::to_writer(file, &data).is_err() {
            return ExitCode::FAILURE;
        }
    } else {
        println!("{data}");
    }
    status
}
