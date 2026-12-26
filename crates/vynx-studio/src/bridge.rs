//! Bridge between the UI thread (Slint) and the async `Controller` from `vynx-app`.
//!
//! The UI never blocks on tokio: commands are sent via a non-blocking
//! `mpsc::UnboundedSender<Command>` to a dedicated background thread running a tokio runtime.
//! `AppEvent` items are forwarded to the supplied callback closure (in the app, this
//! dispatches them to the main thread via `Weak::upgrade_in_event_loop`).
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::sync::mpsc;
use vynx_app::{AppEvent, Command, Controller, ControllerContext, ControllerHandle};

/// How long to wait for cancelled processes to stop cleanly when closing the window.
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(3);

/// Cloneable command sender for Slint window callbacks (does not own the background thread).
#[derive(Clone)]
pub struct BridgeSender {
    cmd_tx: mpsc::UnboundedSender<Command>,
}

impl BridgeSender {
    pub fn send(&self, command: Command) -> bool {
        self.cmd_tx.send(command).is_ok()
    }
}

pub struct StudioBridge {
    pub(crate) runtime: tokio::runtime::Handle,
    cmd_tx: Option<mpsc::UnboundedSender<Command>>,
    worker: Option<JoinHandle<()>>,
}

impl StudioBridge {
    /// Start the background thread with a tokio runtime and the [`Controller`] loop.
    ///
    /// The `on_event` callback runs on the background thread: it should only enqueue
    /// a UI update onto the main thread without doing heavy work.
    pub fn spawn<F>(ctx: ControllerContext, on_event: F) -> Result<Self, String>
    where
        F: Fn(AppEvent) + Send + 'static,
    {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("vynx-studio-bridge".to_string())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .thread_name("vynx-studio-tokio")
                    .build()
                {
                    Ok(rt) => rt,
                    Err(err) => {
                        let _ = ready_tx.send(Err(format!("Failed to start tokio runtime: {err}")));
                        return;
                    }
                };

                runtime.block_on(async move {
                    // Do not hold an extra ControllerHandle inside block_on so dropping
                    // all external senders stops the controller loop automatically.
                    let ControllerHandle {
                        commands,
                        mut events,
                    } = Controller::spawn(ctx);
                    let out_tx = commands.clone();

                    let pump = tokio::spawn(async move {
                        while let Some(event) = events.recv().await {
                            on_event(event);
                        }
                    });

                    if ready_tx
                        .send(Ok((out_tx, tokio::runtime::Handle::current())))
                        .is_err()
                    {
                        // Caller is no longer waiting for the bridge — shut down immediately.
                        let _ = commands.send(Command::Shutdown);
                    }
                    let _ = pump.await;
                });

                // In-flight run tasks have time to kill process trees and flush
                // RunRecord to disk (sending events to a closed channel is safe).
                runtime.shutdown_timeout(SHUTDOWN_DRAIN_TIMEOUT);
            })
            .map_err(|err| format!("Failed to spawn bridge thread: {err}"))?;

        let (cmd_tx, runtime) = ready_rx
            .recv()
            .map_err(|_| "Bridge thread exited before initialization".to_string())??;
        Ok(Self {
            runtime,
            cmd_tx: Some(cmd_tx),
            worker: Some(worker),
        })
    }

    /// Send a command to the controller (`false` if the bridge has already stopped).
    pub fn send(&self, command: Command) -> bool {
        self.cmd_tx
            .as_ref()
            .is_some_and(|tx| tx.send(command).is_ok())
    }

    /// Cloneable command sender for UI callback closures.
    pub fn sender(&self) -> BridgeSender {
        BridgeSender {
            cmd_tx: self.cmd_tx.clone().expect("bridge sender already taken"),
        }
    }

    /// Gracefully stop the bridge: cancel active runs and join the worker thread.
    pub fn stop(&mut self) {
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(Command::Shutdown);
            drop(tx);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for StudioBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    #[test]
    fn bridge_runs_probes_and_stops_cleanly() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base =
            std::env::temp_dir().join(format!("vynx-studio-bridge-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let ctx = ControllerContext::new(
            vynx_core::RunStore::new(base.join("history")),
            base.join("trust.json"),
        );
        let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        let mut bridge = StudioBridge::spawn(ctx, move |event| {
            let name = match &event {
                AppEvent::ProbeFinished(status) => format!("probe:{}", status.provider.as_str()),
                AppEvent::WorktreesPruned { .. } => "pruned".to_string(),
                other => format!("other:{:?}", std::mem::discriminant(other)),
            };
            sink.lock().unwrap().push(name);
        })
        .unwrap();

        // A nonexistent binary returns ProbeFinished safely and quickly.
        let mut configs = BTreeMap::new();
        let cfg = vynx_core::config::ProviderConfig {
            binary: Some("vynx-definitely-missing-cli-xyz".to_string()),
            ..Default::default()
        };
        configs.insert(vynx_core::ProviderId::Codex, cfg);

        assert!(bridge.send(Command::RefreshProbes { configs }));
        assert!(bridge.send(Command::PruneWorktrees));

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let ready = {
                let seen = events.lock().unwrap();
                seen.iter().any(|e| e.starts_with("probe:")) && seen.contains(&"pruned".to_string())
            };
            if ready || std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        bridge.stop();
        let seen = events.lock().unwrap();
        assert!(
            seen.iter().any(|e| e == "probe:codex"),
            "expected probe:codex, got {seen:?}"
        );
        assert!(seen.contains(&"pruned".to_string()));
        drop(bridge);
        let _ = std::fs::remove_dir_all(&base);
    }
}
