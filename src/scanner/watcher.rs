use std::path::PathBuf;
use std::time::Duration;

use tokio::sync::watch;

use crate::db::DbPool;
use crate::paths::resolve_cover_art_dir;
use crate::scanner::Scanner;
use crate::scanner::state::ScanStateHandle;
use crate::scanner::types::{
    DEFAULT_AUTO_SCAN_INTERVAL_SECS, ScanError, ScanMode, ScanResult, ScanTarget,
};

/// Auto-scanner that runs periodic scans in the background.
#[derive(Clone, Debug)]
pub struct AutoScanner {
    pool: DbPool,
    cover_art_dir: PathBuf,
    interval: Duration,
    scan_state: ScanStateHandle,
}

enum AutoScanOutcome {
    Completed(ScanResult),
}

impl AutoScanner {
    /// Create a new auto-scanner with default interval (5 minutes).
    #[must_use]
    pub fn new(pool: DbPool, scan_state: ScanStateHandle) -> Self {
        let cover_art_dir = resolve_cover_art_dir();

        Self {
            pool,
            cover_art_dir,
            interval: Duration::from_secs(DEFAULT_AUTO_SCAN_INTERVAL_SECS),
            scan_state,
        }
    }

    /// Create a new auto-scanner with a custom interval.
    #[must_use]
    pub fn with_interval(pool: DbPool, scan_state: ScanStateHandle, interval_secs: u64) -> Self {
        let cover_art_dir = resolve_cover_art_dir();

        Self {
            pool,
            cover_art_dir,
            interval: Duration::from_secs(interval_secs),
            scan_state,
        }
    }

    /// Start the auto-scanner in the background.
    /// Returns a handle that can be used to stop the scanner.
    #[must_use]
    pub fn start(self) -> AutoScanHandle {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let pool = self.pool;
        let cover_art_dir = self.cover_art_dir;
        let interval = self.interval;
        let scan_state = self.scan_state;

        tokio::spawn(async move {
            Self::run_scan_loop(pool, cover_art_dir, interval, scan_state, shutdown_rx).await;
        });

        AutoScanHandle { shutdown_tx }
    }

    /// Run the scan loop.
    async fn run_scan_loop(
        pool: DbPool,
        cover_art_dir: PathBuf,
        interval: Duration,
        scan_state: ScanStateHandle,
        mut shutdown_rx: watch::Receiver<bool>,
    ) {
        tracing::event!(
            name: "scan.auto.started",
            tracing::Level::INFO,
            scan.interval = ?interval,
            "auto-scanner started"
        );

        loop {
            // Wait for the interval or shutdown signal
            tokio::select! {
                () = tokio::time::sleep(interval) => {
                    // Time to scan
                }
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        tracing::event!(
                            name: "scan.auto.shutdown_signal",
                            tracing::Level::INFO,
                            "auto-scanner received shutdown signal"
                        );
                        break;
                    }
                }
            }

            // Run the scan in a blocking task since it uses diesel
            let pool_clone = pool.clone();
            let cover_art_dir_clone = cover_art_dir.clone();
            let scan_state_clone = scan_state.clone();
            let Some(guard) = scan_state_clone.try_start() else {
                tracing::event!(
                    name: "scan.auto.skipped_in_progress",
                    tracing::Level::DEBUG,
                    "auto-scan skipped because a scan is already running"
                );
                continue;
            };
            let result = tokio::task::spawn_blocking(move || {
                let scanner = Scanner::with_cover_art_dir(pool_clone, cover_art_dir_clone);
                let _guard = guard;
                tracing::event!(
                    name: "scan.auto.started_cycle",
                    tracing::Level::DEBUG,
                    scan.mode = "incremental",
                    "auto-scan cycle started"
                );
                scanner
                    .scan(
                        ScanTarget::AllEnabled,
                        ScanMode::Incremental,
                        Some(&scan_state_clone),
                    )
                    .map(AutoScanOutcome::Completed)
            })
            .await;

            match result {
                Ok(Ok(AutoScanOutcome::Completed(stats))) => {
                    tracing::event!(
                        name: "scan.auto.completed",
                        tracing::Level::INFO,
                        tracks.found = stats.tracks_found,
                        tracks.added = stats.tracks_added,
                        tracks.updated = stats.tracks_updated,
                        tracks.skipped = stats.tracks_skipped,
                        tracks.removed = stats.tracks_removed,
                        tracks.failed = stats.tracks_failed,
                        "auto-scan completed"
                    );
                }
                Ok(Err(ScanError::NoMusicFolders)) => {
                    tracing::event!(
                        name: "scan.auto.skipped_no_folders",
                        tracing::Level::DEBUG,
                        "auto-scan skipped because no music folders are configured"
                    );
                }
                Ok(Err(e)) => {
                    tracing::event!(
                        name: "scan.auto.failed",
                        tracing::Level::ERROR,
                        error = %e,
                        "auto-scan failed"
                    );
                }
                Err(e) => {
                    tracing::event!(
                        name: "scan.auto.task_panic",
                        tracing::Level::ERROR,
                        error = %e,
                        "auto-scan task panicked"
                    );
                }
            }
        }

        tracing::event!(
            name: "scan.auto.stopped",
            tracing::Level::INFO,
            "auto-scanner stopped"
        );
    }
}

/// Handle for controlling the auto-scanner.
#[derive(Debug)]
pub struct AutoScanHandle {
    shutdown_tx: watch::Sender<bool>,
}

impl AutoScanHandle {
    /// Stop the auto-scanner.
    pub fn stop(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}
