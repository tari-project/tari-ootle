//  Copyright 2021. The Tari Project
//
//  Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//  following conditions are met:
//
//  1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
//  disclaimer.
//
//  2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//  following disclaimer in the documentation and/or other materials provided with the distribution.
//
//  3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//  products derived from this software without specific prior written permission.
//
//  THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//  INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//  DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//  SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//  SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//  WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
//  USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

use std::{
    process,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use anyhow::Context;
use log::*;
use tari_consensus::hotstuff::HotstuffEvent;
use tari_epoch_manager::{EpochManagerEvent, EpochManagerReader};
use tari_networking::NetworkingService;
use tari_ootle_common_types::diag_event;
use tari_ootle_storage::{StateStore, consensus_models::Block};
use tari_shutdown::Shutdown;

// use tokio::signal::unix::{signal, SignalKind};
use crate::{Services, ValidatorNodeStateStore};

const LOG_TARGET: &str = "tari::validator_node";
struct PanicNotifier {
    triggered: AtomicBool,
    notify: tokio::sync::Notify,
}

impl PanicNotifier {
    fn new() -> Self {
        Self {
            triggered: AtomicBool::new(false),
            notify: tokio::sync::Notify::new(),
        }
    }

    fn trigger(&self) {
        self.triggered.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    async fn notified(&self) {
        let notified = self.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.triggered.load(Ordering::SeqCst) {
            return;
        }
        notified.await;
    }
}

lazy_static::lazy_static! {
    static ref PANIC_NOTIFIER: PanicNotifier = PanicNotifier::new();
}

pub fn trigger_panic_notifier() {
    PANIC_NOTIFIER.trigger();
}

pub struct ValidatorNode {
    services: Services<ValidatorNodeStateStore>,
}

impl ValidatorNode {
    pub fn new(services: Services<ValidatorNodeStateStore>) -> Self {
        Self { services }
    }

    pub async fn start(mut self, shutdown: Shutdown) -> Result<(), anyhow::Error> {
        let mut hotstuff_events = self.services.consensus_handle.subscribe_to_hotstuff_events()?;
        let mut epoch_manager_events = self.services.epoch_manager.subscribe();
        let mut hotstuff_events_closed = false;
        let mut epoch_events_closed = false;

        let mut service_error = None;
        loop {
            let metrics = tokio::runtime::Handle::current().metrics();
            info!(
                target: LOG_TARGET,
                "Tokio runtime metrics: num_alive_tasks={}, num_workers={}, global_queue_depth={}",
                metrics.num_alive_tasks(),
                metrics.num_workers(),
                metrics.global_queue_depth(),
            );

            tokio::select! {
                _ = PANIC_NOTIFIER.notified() => {
                    error!(target: LOG_TARGET, "💤 Panic detected in another task. Shutting down...");
                    self.services.diagnostics.emit(diag_event!(error, "node.shutdown", "Shutting down after a panic in another task", reason => "panic"));
                    shutdown.trigger();
                    break;
                },
                _ = tokio::signal::ctrl_c() => {
                    info!(target: LOG_TARGET, "💤 Received SIGINT");
                    self.services.diagnostics.emit(diag_event!(info, "node.shutdown", "Shutting down on SIGINT", reason => "sigint"));
                    shutdown.trigger();
                    break;
                },

                result = hotstuff_events.recv(), if !hotstuff_events_closed => match result {
                    Ok(event) => if let Err(err) = self.handle_hotstuff_event(event).await {
                        error!(target: LOG_TARGET, "Error handling hotstuff event: {}", err);
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        warn!(target: LOG_TARGET, "Hotstuff event subscriber lagged by {} event(s)", n);
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        warn!(target: LOG_TARGET, "Hotstuff event stream closed");
                        hotstuff_events_closed = true;
                    },
                },

                result = epoch_manager_events.recv(), if !epoch_events_closed => match result {
                    Ok(event) => if let Err(err) = self.handle_epoch_manager_event(event).await {
                        error!(target: LOG_TARGET, "Error handling epoch manager event: {}", err);
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        warn!(target: LOG_TARGET, "Epoch manager event subscriber lagged by {} event(s)", n);
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        warn!(target: LOG_TARGET, "Epoch manager event stream closed");
                        epoch_events_closed = true;
                    },
                },

                result = self.services.on_any_exit() => {
                    match result {
                        Ok(_) => {
                            if !shutdown.is_triggered() {
                                warn!(target: LOG_TARGET, "❓️ A service has exited unexpectedly. Shutting down...");
                                self.services.diagnostics.emit(diag_event!(
                                    warn,
                                    "node.service_exited",
                                    "A service exited unexpectedly. Shutting down",
                                    reason => "service_exited"
                                ));
                            }
                            shutdown.trigger();
                            break;
                        },
                        Err(err) => {
                            error!(target: LOG_TARGET, "Error in service: {}", err);
                            self.services.diagnostics.emit(diag_event!(
                                error,
                                "node.task_failed",
                                "A service task failed: {err}",
                                error => &err
                            ));
                            shutdown.trigger();
                            service_error = Some(err);
                            break;
                        }
                    }
                }
            }
        }

        self.join_services(service_error).await
    }

    /// Waits for every service to stop after shutdown is triggered. A service failure that caused the shutdown is
    /// returned in preference to any error raised while the remaining services stop.
    async fn join_services(self, service_error: Option<anyhow::Error>) -> Result<(), anyhow::Error> {
        // Just exit ASAP on panic
        info!(target: LOG_TARGET, "💤 Waiting for all services to shut down... ctrl+c to force shutdown");
        let join_res = tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                // Second SIGINT forces shutdown
                warn!(target: LOG_TARGET, "💤 Shutdown NOW");
                process::exit(1);
            },
            res = tokio::time::timeout(Duration::from_secs(20), self.services.join_all()) => {
                res.context("Timeout waiting for all workers to end").and_then(|r| r)
            }
        };

        if let Some(err) = service_error {
            if let Err(join_err) = join_res {
                warn!(target: LOG_TARGET, "Error while shutting down services after task failure: {join_err}");
            }
            return Err(err);
        }

        join_res?;
        info!(target: LOG_TARGET, "🏁 All services have exited cleanly");

        Ok(())
    }

    async fn handle_epoch_manager_event(&mut self, event: EpochManagerEvent) -> Result<(), anyhow::Error> {
        let EpochManagerEvent::EpochChanged { epoch, .. } = event else {
            return Ok(());
        };
        let all_vns = self.services.epoch_manager.get_all_validator_nodes(epoch).await?;
        self.services
            .networking
            .set_want_peers(all_vns.into_iter().map(|vn| vn.address.as_peer_id()))
            .await?;

        Ok(())
    }

    async fn handle_hotstuff_event(&self, event: HotstuffEvent) -> Result<(), anyhow::Error> {
        info!(target: LOG_TARGET, "🔥 consensus event: {event}");

        let HotstuffEvent::BlockCommitted { block_id, .. } = event else {
            return Ok(());
        };

        let block = self.services.state_store.with_read_tx(|tx| Block::get(tx, &block_id))?;

        info!(target: LOG_TARGET, "🏁 Block {} committed", block);

        let finalized_transactions = block
            .commands()
            .iter()
            .filter_map(|cmd| cmd.finalising())
            .map(|t| *t.id())
            .collect::<Vec<_>>();

        if finalized_transactions.is_empty() {
            return Ok(());
        }

        info!(target: LOG_TARGET, "🏁 Removing {} finalized transaction(s) from mempool", finalized_transactions.len());
        if let Err(err) = self.services.mempool.remove_transactions(finalized_transactions).await {
            error!(target: LOG_TARGET, "Failed to remove transaction from mempool: {}", err);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[tokio::test]
    async fn trigger_before_wait_still_wakes_waiter() {
        let notifier = PanicNotifier::new();
        notifier.trigger();

        tokio::time::timeout(Duration::from_millis(100), notifier.notified())
            .await
            .expect("notified should resolve immediately after a prior trigger");
        tokio::time::timeout(Duration::from_millis(100), notifier.notified())
            .await
            .expect("latched trigger should remain observable on subsequent waits");
    }

    #[tokio::test]
    async fn trigger_wakes_active_waiter() {
        let notifier = Arc::new(PanicNotifier::new());
        let waiter_notifier = notifier.clone();
        let handle = tokio::spawn(async move {
            waiter_notifier.notified().await;
        });

        tokio::task::yield_now().await;
        notifier.trigger();

        tokio::time::timeout(Duration::from_millis(100), handle)
            .await
            .expect("active waiter should be woken")
            .unwrap();
    }
}
