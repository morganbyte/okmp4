//! The `doctor` and `update` commands.

use std::io::Write;
use std::process::ExitCode;

use okmp4_core::{Installed, Options, Program, Updated, inspect, update as update_programs};
use tokio_util::sync::CancellationToken;

use crate::ui::Ui;

fn line(program: &Program) -> String {
    let version = program.version.as_deref();
    let state = match &program.installed {
        Installed::System(path) | Installed::Own(path) => {
            let whose = if matches!(program.installed, Installed::Own(_)) {
                "kept by okmp4"
            } else {
                "of your system"
            };
            match version {
                Some(version) => format!("{version}, {whose}: {}", path.display()),
                None => format!("does not run: {}", path.display()),
            }
        }
        Installed::Missing => "not installed; okmp4 downloads it when needed".to_owned(),
        Installed::Unavailable => "not installed, and there is no download for it".to_owned(),
    };
    format!(
        "{:<8}{state}\n{:<8}used for {}",
        program.name, "", program.purpose
    )
}

/// Whether something would fail.
fn broken(program: &Program) -> bool {
    match program.installed {
        Installed::System(_) | Installed::Own(_) => program.version.is_none(),
        Installed::Missing => false,
        Installed::Unavailable => true,
    }
}

pub(crate) async fn doctor() -> ExitCode {
    let programs = inspect(&Options::default()).await;
    let mut out = std::io::stdout();
    for program in &programs {
        let _ = writeln!(out, "{}", line(program));
    }
    if programs.iter().any(broken) {
        say!("error: some programs are missing or do not run");
        return ExitCode::from(6);
    }
    ExitCode::SUCCESS
}

pub(crate) async fn update(cancel: &CancellationToken, ui: &Ui) -> ExitCode {
    let result = update_programs(&Options::default(), cancel, |event| ui.handle(event)).await;
    ui.finish();
    match result {
        Ok(updated) => {
            let text = match updated {
                Updated::To(version) => format!("yt-dlp updated to {version}"),
                Updated::Current(version) => format!("yt-dlp {version} is the latest"),
                Updated::System(path) => format!(
                    "okmp4 uses the yt-dlp of your system ({}): update it the way you installed it",
                    path.display()
                ),
            };
            let _ = writeln!(std::io::stdout(), "{text}");
            ExitCode::SUCCESS
        }
        Err(error) => crate::fail(&error),
    }
}
