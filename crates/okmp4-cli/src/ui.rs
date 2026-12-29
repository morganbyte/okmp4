//! Shows engine events in the terminal, or as plain lines when there is none.

use std::cell::RefCell;
use std::io::{IsTerminal, stderr};
use std::time::Duration;

use indicatif::{HumanBytes, ProgressBar, ProgressStyle};
use okmp4_core::{Event, Notice};

const WITH_TOTAL: &str = "{bar:30} {percent:>3}%  {bytes} / {total_bytes}  \
                          {bytes_per_sec}  ETA {eta}  {msg}";
const WITHOUT_TOTAL: &str = "{spinner} {bytes}  {bytes_per_sec}  {msg}";

pub(crate) struct Ui {
    mode: Mode,
    state: RefCell<State>,
}

enum Mode {
    Quiet,
    Plain,
    Bar,
}

#[derive(Default)]
struct State {
    bar: Option<ProgressBar>,
    total: Option<u64>,
    /// Last tenth printed in plain mode.
    tenth: u64,
}

impl Ui {
    pub fn new(quiet: bool) -> Self {
        let mode = if quiet {
            Mode::Quiet
        } else if stderr().is_terminal() {
            Mode::Bar
        } else {
            Mode::Plain
        };
        Self {
            mode,
            state: RefCell::default(),
        }
    }

    pub fn handle(&self, event: Event) {
        if matches!(self.mode, Mode::Quiet) {
            return;
        }
        let mut state = self.state.borrow_mut();
        match event {
            Event::Started {
                path,
                total,
                resumed,
                ranges,
            } => {
                if let Some(old) = state.bar.take() {
                    old.finish_and_clear();
                }
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let size = total.map_or("unknown size".into(), |t| HumanBytes(t).to_string());
                let mut line = format!("{name} ({size})");
                if resumed > 0 {
                    line += &format!(", resuming from {}", HumanBytes(resumed));
                }
                if !ranges {
                    line += ", cannot be resumed if interrupted";
                }
                say!("{line}");
                state.total = total;
                state.tenth = total.filter(|t| *t > 0).map_or(0, |t| resumed * 10 / t);
                if matches!(self.mode, Mode::Bar) {
                    state.bar = Some(bar(total, resumed));
                }
            }
            Event::Progress {
                downloaded,
                connections,
            } => match (&state.bar, state.total) {
                (Some(bar), _) => {
                    bar.set_position(downloaded);
                    let s = if connections == 1 { "" } else { "s" };
                    bar.set_message(format!("{connections} connection{s}"));
                }
                (None, Some(total)) if total > 0 => {
                    let tenth = downloaded * 10 / total;
                    if tenth > state.tenth {
                        state.tenth = tenth;
                        say!("{}%", tenth * 10);
                    }
                }
                _ => {}
            },
            Event::Notice(notice) => {
                let text = match notice {
                    Notice::Restarted => {
                        "Starting over: the remote file changed or cannot be verified".to_owned()
                    }
                    Notice::Retrying { delay, reason } => {
                        format!("{reason}; retrying in {:.1}s", delay.as_secs_f64())
                    }
                    _ => return,
                };
                match &state.bar {
                    Some(bar) => bar.suspend(|| say!("{text}")),
                    None => say!("{text}"),
                }
            }
            _ => {}
        }
    }

    pub fn finish(&self) {
        if let Some(bar) = self.state.borrow_mut().bar.take() {
            bar.finish_and_clear();
        }
    }
}

fn bar(total: Option<u64>, resumed: u64) -> ProgressBar {
    let (bar, template) = match total {
        Some(total) => (ProgressBar::new(total), WITH_TOTAL),
        None => (ProgressBar::new_spinner(), WITHOUT_TOTAL),
    };
    let style = ProgressStyle::with_template(template).expect("the template is valid");
    bar.set_style(style.progress_chars("=> "));
    bar.set_position(resumed);
    // Resumed bytes must not count towards the speed.
    bar.reset_eta();
    bar.enable_steady_tick(Duration::from_millis(200));
    bar
}
