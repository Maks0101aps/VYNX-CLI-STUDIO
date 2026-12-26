//! Мост между потоком UI (Slint) и асинхронным `Controller` из `vynx-app`.
//!
//! UI никогда не блокируется на tokio: команды уходят через безблокирующий
//! `mpsc::UnboundedSender<Command>` в выделенный фоновый поток с tokio runtime.
//! События `AppEvent` передаются в переданный замыканием колбэк (в приложении он
//! перекидывает их в главный поток через `Weak::upgrade_in_event_loop`).
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::sync::mpsc;
use vynx_app::{AppEvent, Command, Controller, ControllerContext, ControllerHandle};

/// Сколько ждать корректной остановки отменённых процессов при закрытии окна.
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(3);

/// Клонируемый отправитель команд для колбэков окна Slint (не держит фоновый поток).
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
    /// Запустить фоновый поток с tokio runtime и циклом [`Controller`].
    ///
    /// Колбэк `on_event` вызывается на фоновом потоке: внутри него нужно лишь
    /// поставить обновление UI в очередь главного потока, не выполняя долгую работу.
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
                        let _ = ready_tx
                            .send(Err(format!("Не удалось запустить tokio runtime: {err}")));
                        return;
                    }
                };

                runtime.block_on(async move {
                    // Не храним лишний ControllerHandle внутри block_on, чтобы закрытие
                    // всех внешних отправителей само останавливало цикл контроллера.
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
                        // Вызывающая сторона уже не ждёт мост — гасим сразу.
                        let _ = commands.send(Command::Shutdown);
                    }
                    let _ = pump.await;
                });

                // Запущенные задачи запусков успевают убить деревья процессов и
                // дописать RunRecord на диск (отправка событий в закрытый канал безопасна).
                runtime.shutdown_timeout(SHUTDOWN_DRAIN_TIMEOUT);
            })
            .map_err(|err| format!("Не удалось создать поток моста: {err}"))?;

        let (cmd_tx, runtime) = ready_rx
            .recv()
            .map_err(|_| "Поток моста завершился до инициализации".to_string())??;
        Ok(Self {
            runtime,
            cmd_tx: Some(cmd_tx),
            worker: Some(worker),
        })
    }

    /// Отправить команду в контроллер (`false`, если мост уже остановлен).
    pub fn send(&self, command: Command) -> bool {
        self.cmd_tx
            .as_ref()
            .is_some_and(|tx| tx.send(command).is_ok())
    }

    /// Клонируемая точка отправки команд для замыканий UI-колбэков.
    pub fn sender(&self) -> BridgeSender {
        BridgeSender {
            cmd_tx: self.cmd_tx.clone().expect("bridge sender already taken"),
        }
    }

    /// Мягко остановить мост: отменить активные запуски и дождаться потока.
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

        // Несуществующий бинарник возвращает ProbeFinished безопасно и быстро.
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
            "ожидался probe:codex, получено {seen:?}"
        );
        assert!(seen.contains(&"pruned".to_string()));
        drop(bridge);
        let _ = std::fs::remove_dir_all(&base);
    }
}
