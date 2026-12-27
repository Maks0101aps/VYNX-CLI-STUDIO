//! Full-screen terminal UI for VYNX built with Ratatui + Crossterm (0.3.1).
pub(crate) mod app;
pub(crate) mod input;
pub(crate) mod theme;
pub(crate) mod ui;

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{self, Event};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use tokio::sync::mpsc;
use vynx_app::{
    AppEvent, Command as ControllerCommand, Controller, ControllerContext, ControllerHandle,
};

pub(crate) use app::StartTab;
use app::{App, AppCommand};
use vynx_core::VynxError;

struct TerminalSession {
    active: bool,
}

impl TerminalSession {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(err);
        }
        let session = Self { active: true };
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = restore_terminal_raw();
            previous(info);
        }));
        Ok(session)
    }

    fn restore(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        restore_terminal_raw()
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn restore_terminal_raw() -> io::Result<()> {
    let mut stdout = io::stdout();
    disable_raw_mode()?;
    execute!(stdout, LeaveAlternateScreen)?;
    stdout.flush()
}

async fn run_fallback(project: Option<&Path>, start_tab: StartTab) -> Result<i32, VynxError> {
    match (project, start_tab) {
        (Some(path), _) => crate::commands::menu::setup(path).await,
        (None, _) => crate::commands::menu::menu().await,
    }
}

pub(crate) async fn run(
    initial_project: Option<&Path>,
    start_tab: StartTab,
) -> Result<i32, VynxError> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return run_fallback(initial_project, start_tab).await;
    }
    let project: PathBuf =
        crate::commands::canonical_project(initial_project.unwrap_or_else(|| Path::new(".")))?;

    let mut app = App::new(project, start_tab)?;
    app.reload_history();

    // Try to open the TUI. If the terminal doesn't support alternate screen, fall back to line-oriented mode.
    let mut session = match TerminalSession::enter() {
        Ok(session) => session,
        Err(_) => return run_fallback(initial_project, start_tab).await,
    };
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = match Terminal::new(backend) {
        Ok(term) => term,
        Err(err) => {
            let _ = session.restore();
            return Err(VynxError::Io(err));
        }
    };
    if let Err(err) = terminal.clear() {
        let _ = session.restore();
        return Err(VynxError::Io(err));
    }

    let (key_tx, mut key_rx) = mpsc::unbounded_channel::<Event>();
    std::thread::spawn(move || {
        while let Ok(ev) = event::read() {
            if key_tx.send(ev).is_err() {
                break;
            }
        }
    });

    let ControllerHandle {
        commands: cmd_tx,
        events: mut msg_rx,
    } = Controller::spawn(ControllerContext::new(
        app.run_store.clone(),
        app.trust_store_path.clone(),
    ));
    let _ = cmd_tx.send(ControllerCommand::RefreshProbes {
        configs: app.configs.clone(),
    });
    let _ = cmd_tx.send(ControllerCommand::CheckUpdate);

    let result = event_loop(&mut terminal, &mut app, &mut key_rx, &cmd_tx, &mut msg_rx).await;
    let _ = terminal.show_cursor();
    let restore_result = session.restore();
    match (result, restore_result) {
        (Ok(()), Ok(())) => Ok(0),
        (Err(err), _) => Err(VynxError::Io(err)),
        (Ok(()), Err(err)) => Err(VynxError::Io(err)),
    }
}

async fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    key_rx: &mut mpsc::UnboundedReceiver<Event>,
    cmd_tx: &mpsc::UnboundedSender<ControllerCommand>,
    msg_rx: &mut mpsc::UnboundedReceiver<AppEvent>,
) -> io::Result<()> {
    let mut dirty = true;
    loop {
        if dirty {
            terminal.draw(|frame| ui::draw(frame, app))?;
            dirty = false;
        }
        if app.should_quit {
            break;
        }
        tokio::select! {
            biased;
            maybe_key = key_rx.recv() => {
                match maybe_key {
                    Some(Event::Key(key)) => {
                        let commands = app.handle_key(key);
                        execute_commands(app, commands, cmd_tx);
                        dirty = true;
                    }
                    Some(Event::Resize(_, _)) => dirty = true,
                    Some(_) => {}
                    None => break,
                }
            }
            maybe_msg = msg_rx.recv() => {
                match maybe_msg {
                    Some(msg) => {
                        app.handle_msg(msg);
                        dirty = true;
                    }
                    None => break,
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(100)) => {
                app.tick = app.tick.wrapping_add(1);
                // Redraw to animate spinners, timers, and toast expiration.
                if app.active_run.is_some()
                    || app.active_toast().is_some()
                    || app.probes.values().any(|p| matches!(p, app::ProbeView::Checking))
                    || app.quotas.values().any(|q| matches!(q, app::QuotaView::Checking))
                {
                    dirty = true;
                }
            }
        }
    }

    // When quitting during an active run, cancel via the controller and wait
    // for graceful process-tree shutdown (up to 3s).
    if let Some(run) = app.active_run.take() {
        let _ = cmd_tx.send(ControllerCommand::CancelRun {
            run_id: run.id.clone(),
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        let _ = terminal.draw(|frame| ui::draw_closing(frame, app));
        while Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(200), msg_rx.recv()).await {
                Ok(Some(AppEvent::RunCompleted { run_id, .. })) if run_id == run.id => break,
                Ok(Some(_)) | Err(_) => continue,
                Ok(None) => break,
            }
        }
    }
    let _ = cmd_tx.send(ControllerCommand::Shutdown);
    Ok(())
}

fn execute_commands(
    app: &mut App,
    commands: Vec<AppCommand>,
    cmd_tx: &mpsc::UnboundedSender<ControllerCommand>,
) {
    for command in commands {
        match command {
            AppCommand::RefreshProbes => {
                app.refresh_probes_state();
                let _ = cmd_tx.send(ControllerCommand::RefreshProbes {
                    configs: app.configs.clone(),
                });
            }
            AppCommand::RefreshQuotas => {
                app.mark_quotas_checking();
                let _ = cmd_tx.send(ControllerCommand::RefreshQuotas {
                    configs: app.configs.clone(),
                });
            }
            AppCommand::StartRun(spec) => {
                let _ = cmd_tx.send(ControllerCommand::StartRun(spec));
            }
            AppCommand::CancelRun { run_id } => {
                let _ = cmd_tx.send(ControllerCommand::CancelRun { run_id });
            }
            AppCommand::CancelStep { run_id, step } => {
                let _ = cmd_tx.send(ControllerCommand::CancelStep { run_id, step });
            }
            AppCommand::Quit => app.should_quit = true,
        }
    }
}
