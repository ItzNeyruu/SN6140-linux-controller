use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use eframe::egui;

use crate::control::{
    authenticate_and_apply, has_boot_default_conf, ApplyOutcome, AudioConfig, SecretPassword,
};
use crate::hardware::{
    discover_sn6140, poll_hw_params, read_pipewire_graph_state, GraphTelemetry, HardwareState,
    Sn6140Device,
};

pub enum WorkerCommand {
    ApplyConfig {
        node_name: String,
        config: AudioConfig,
        password: SecretPassword,
    },
}

pub enum WorkerEvent {
    DiscoveryFinished(Result<Sn6140Device, String>),
    TelemetryUpdate {
        hw_state: HardwareState,
        graph: Option<GraphTelemetry>,
    },
    ApplyFinished {
        outcome: ApplyOutcome,
        applied_config: AudioConfig,
        boot_default_saved: bool,
    },
}

pub struct BackgroundHandle {
    cmd_tx: Sender<WorkerCommand>,
    event_rx: Receiver<WorkerEvent>,
    shutdown: Arc<AtomicBool>,
}

impl BackgroundHandle {
    pub fn spawn(ctx: egui::Context) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCommand>();
        let (event_tx, event_rx) = mpsc::channel::<WorkerEvent>();
        let shutdown = Arc::new(AtomicBool::new(false));

        let discovery_tx = event_tx.clone();
        let discovery_ctx = ctx.clone();
        let poller_shutdown = Arc::clone(&shutdown);

        // Initial discovery + 500ms hardware & graph telemetry poller thread.
        thread::spawn(move || {
            let discovery = discover_sn6140();
            let card_index = discovery.as_ref().ok().map(|d| d.card_index);

            let _ = discovery_tx.send(WorkerEvent::DiscoveryFinished(discovery));
            discovery_ctx.request_repaint();

            let Some(card_idx) = card_index else {
                return;
            };

            let mut last_hw: Option<HardwareState> = None;
            let mut last_graph: Option<GraphTelemetry> = None;
            let mut tick_count: u32 = 0;

            while !poller_shutdown.load(Ordering::Relaxed) {
                let hw_state = poll_hw_params(card_idx);

                // Poll `pw-metadata` on initial tick and every 4th tick (2s) to stay lightweight.
                let graph = if tick_count % 4 == 0 {
                    read_pipewire_graph_state().ok()
                } else {
                    last_graph.clone()
                };

                let changed = last_hw.as_ref() != Some(&hw_state) || last_graph != graph;
                if changed {
                    last_hw = Some(hw_state.clone());
                    last_graph = graph.clone();
                    if discovery_tx
                        .send(WorkerEvent::TelemetryUpdate { hw_state, graph })
                        .is_err()
                    {
                        break;
                    }
                    discovery_ctx.request_repaint();
                }

                tick_count = tick_count.wrapping_add(1);
                thread::sleep(Duration::from_millis(500));
            }
        });

        // Dedicated command execution thread so sudo/shell/systemd calls never freeze the UI.
        let cmd_event_tx = event_tx;
        let cmd_ctx = ctx;
        thread::spawn(move || {
            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    WorkerCommand::ApplyConfig {
                        node_name,
                        config,
                        password,
                    } => {
                        let outcome = authenticate_and_apply(&node_name, &config, password);
                        let boot_default_saved = has_boot_default_conf();
                        if cmd_event_tx
                            .send(WorkerEvent::ApplyFinished {
                                outcome,
                                applied_config: config,
                                boot_default_saved,
                            })
                            .is_err()
                        {
                            break;
                        }
                        cmd_ctx.request_repaint();
                    }
                }
            }
        });

        Self {
            cmd_tx,
            event_rx,
            shutdown,
        }
    }

    pub fn send(&self, cmd: WorkerCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn try_recv(&self) -> Option<WorkerEvent> {
        self.event_rx.try_recv().ok()
    }
}

impl Drop for BackgroundHandle {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }
}
