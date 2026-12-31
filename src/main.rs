#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod dialogs;
mod jobs;
mod platform;
#[cfg(feature = "ui-smoke")]
mod smoke;
mod state;
#[cfg(test)]
mod tests;
mod ui;
#[cfg(test)]
mod ui_tests;

use platform::Platform;
use state::Desktop;
use std::{env, path::PathBuf};

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let arg = env::args_os().nth(1);
    if arg.as_deref() == Some("--help".as_ref()) {
        println!("VSCTree [WORKING_COPY] | --probe | --status WORKING_COPY");
        return Ok(());
    }
    let platform = Platform::discover()?;
    let client = platform.svn();
    let version = client.version()?;
    if arg.as_deref() == Some("--probe".as_ref()) {
        println!(
            "VSCTree {} · SVN {} · HTTPS + file · {}",
            env!("CARGO_PKG_VERSION"),
            version,
            platform.exe.display()
        );
        return Ok(());
    }
    if arg.as_deref() == Some("--status".as_ref()) {
        let root = env::args_os().nth(2).ok_or("Missing working copy")?;
        let jobs::Workspace {
            wc,
            snapshot,
            revisions,
            ..
        } = jobs::open_workspace(&platform, &PathBuf::from(root), Default::default())?;
        if snapshot.wc_locked {
            eprintln!(
                "{} working copy locked. Read-only until the lock is released.",
                if wc.git.is_some() { "Git" } else { "SVN" }
            );
        }
        if snapshot.incomplete {
            eprintln!("Incomplete working copy. Review the interrupted operation before updating.");
        }
        for e in &snapshot.entries {
            if wc.git.is_some() {
                println!(
                    "{:?}\t{}\t{}",
                    e.status,
                    ui::stage_label(e, false),
                    e.path.display()
                )
            } else {
                println!("{:?}\t{}", e.status, e.path.display())
            }
        }
        if let Some(g) = wc.git {
            println!(
                "Git {} · {} · {}",
                g.version,
                g.branch.as_deref().unwrap_or("HEAD"),
                g.head.as_deref().unwrap_or("unborn")
            );
        } else {
            println!("{}", state::revision_label(revisions, false));
        }
        println!(
            "{} changes, {} conflicts",
            snapshot.entries.len(),
            snapshot.conflicts.len()
        );
        return Ok(());
    }
    let settings = platform.load()?;
    let size = settings.window.unwrap_or([1280.0, 800.0]);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("app.vsctree.desktop")
            .with_inner_size(size)
            .with_min_inner_size([880., 560.])
            .with_title("VSCTree"),
        centered: true,
        ..Default::default()
    };
    let start = arg.map(PathBuf::from);
    eframe::run_native(
        "VSCTree",
        options,
        Box::new(move |cc| {
            ui::configure(&cc.egui_ctx, settings.zoom);
            Ok(Box::new(Desktop::new(
                platform,
                settings,
                version,
                cc.egui_ctx.clone(),
                start,
            )))
        }),
    )?;
    Ok(())
}
fn main() {
    if let Err(err) = run() {
        eprintln!("VSCTree: {err}");
        if !std::env::args_os()
            .skip(1)
            .any(|x| x == "--probe" || x == "--status")
        {
            rfd::MessageDialog::new()
                .set_title("VSCTree")
                .set_description(format!("无法启动 / Could not start\n{err}"))
                .set_level(rfd::MessageLevel::Error)
                .show();
        }
        std::process::exit(1)
    }
}
