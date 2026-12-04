//! Looking for and installing a newer version, in the background.

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use egui::{Context, Ui};
use padcraft_update::Release;

use crate::PadCraft;

const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Release),
    Installing(String),
    Installed,
    Failed(String),
}

enum Answer {
    Checked(Result<Option<Release>, String>),
    Installed(Result<(), String>),
}

#[derive(Default)]
pub struct Updates {
    state: State,
    waiting: Option<Receiver<Answer>>,
    checked: Option<Instant>,
    /// Asked for by hand, so say how it went.
    asked: bool,
    restart: bool,
}

impl Updates {
    pub fn restart_if_installed(&mut self) {
        if std::mem::take(&mut self.restart)
            && let Err(e) = padcraft_update::restart()
        {
            eprintln!("{e}");
        }
    }

    fn start(&mut self, ctx: &Context, work: impl FnOnce() -> Answer + Send + 'static) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
        self.waiting = Some(rx);
    }
}

impl PadCraft {
    pub(crate) fn check_for_updates(&mut self, asked: bool) {
        if matches!(self.updates.state, State::Checking | State::Installing(_) | State::Installed) {
            return;
        }
        self.updates.asked = asked;
        self.updates.checked = Some(Instant::now());
        self.updates.state = State::Checking;
        self.updates.start(&self.ctx.clone(), || Answer::Checked(padcraft_update::check(CURRENT)));
    }

    pub(crate) fn update_tick(&mut self, ctx: &Context) {
        // Tests drive the window with no network.
        if cfg!(debug_assertions) && self.updates.checked.is_none() {
            return;
        }
        if self.config.check_updates && self.updates.checked.is_none_or(|t| t.elapsed() >= EVERY) {
            self.check_for_updates(false);
        }
        if let Some(answer) = self.updates.waiting.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.updates.waiting = None;
            match answer {
                Answer::Checked(Ok(Some(release))) => self.updates.state = State::Available(release),
                Answer::Checked(Ok(None)) => self.updates.state = State::Current,
                // A check nobody asked for fails quietly, for example with no connection.
                Answer::Checked(Err(e)) => self.updates.state = if self.updates.asked { State::Failed(e) } else { State::Idle },
                Answer::Installed(Ok(())) => {
                    self.updates.state = State::Installed;
                    self.updates.restart = true;
                    // The usual closing path saves everything first, then the new version starts.
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Answer::Installed(Err(e)) => {
                    self.status = format!("The update was not installed: {e}");
                    self.updates.state = State::Failed(e);
                }
            }
        }
    }

    pub(crate) fn update_button(&mut self, ui: &mut Ui) {
        match &self.updates.state {
            State::Available(release) => {
                if ui
                    .button(format!("Update to {}", release.version))
                    .on_hover_text("Downloads, installs and restarts PadCraft")
                    .clicked()
                {
                    let release = release.clone();
                    self.updates.state = State::Installing(release.version.clone());
                    self.autosave(true);
                    let work = padcraft_core::config::config_dir().join("update");
                    self.updates
                        .start(ui.ctx(), move || Answer::Installed(padcraft_update::install(&release, &work)));
                }
            }
            State::Installing(version) => {
                ui.small(format!("Installing {version}…"));
            }
            State::Failed(_) => {
                ui.hyperlink_to("Download updates", padcraft_update::RELEASES_PAGE);
            }
            _ => {}
        }
    }

    /// What Settings says about the last check.
    pub(crate) fn update_status(&self) -> Option<String> {
        Some(match &self.updates.state {
            State::Idle => return None,
            State::Checking => "Checking…".into(),
            State::Current => format!("PadCraft {CURRENT} is up to date."),
            State::Available(r) => format!("PadCraft {} is available: use the Update button at the bottom left.", r.version),
            State::Installing(v) => format!("Installing {v}…"),
            State::Installed => "Installed. Restarting…".into(),
            State::Failed(e) => e.clone(),
        })
    }
}
