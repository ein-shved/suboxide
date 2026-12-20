use std::path::Path;
use std::time::{Duration, SystemTime};

use diesel::connection::SimpleConnection;
use diesel::prelude::*;

use super::AutoScanner;
use crate::db::{DbConfig, MusicFolderRepository, SettingsRepository, initialize_database};
use crate::models::music::NewMusicFolder;
use crate::scanner::{ScanState, ScanStateHandle};

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

async fn wait(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("condition before timeout");
}

fn wave(path: &Path) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("directories");
    let mut bytes = b"RIFF".to_vec();
    bytes.extend_from_slice(&16036_u32.to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    bytes.extend_from_slice(&8000_u32.to_le_bytes());
    bytes.extend_from_slice(&16000_u32.to_le_bytes());
    bytes.extend_from_slice(b"\x02\0\x10\0data");
    bytes.extend_from_slice(&16000_u32.to_le_bytes());
    bytes.resize(16044, 0);
    std::fs::write(path, bytes).expect("WAV");
}

async fn timer_scans_pending_song(pool: crate::db::DbPool, root: &Path, state: ScanStateHandle) {
    let runs = || {
        diesel::sql_query("SELECT count(*) AS count FROM scan_runs")
            .get_result::<Count>(&mut pool.get().expect("connection"))
            .expect("scan count")
            .count
    };
    let before = runs();
    let interval = Duration::from_millis(100);
    let (shutdown, shutdown_rx) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(AutoScanner::run_scan_loop(
        pool.clone(),
        root.join("covers"),
        interval,
        state,
        AutoScanner::timer_wait(interval),
        shutdown_rx,
    ));
    wait(|| {
        let songs = diesel::sql_query("SELECT count(*) AS count FROM songs")
            .get_result::<Count>(&mut pool.get().expect("connection"))
            .expect("songs")
            .count;
        songs == 3 && runs() >= before + 2
    })
    .await;
    shutdown.send(true).expect("timer shutdown");
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("timer stopped")
        .expect("timer task");
}

#[tokio::test]
async fn native_event_triggers_existing_scan_without_self_feedback_and_stops() {
    let root = std::env::temp_dir().join(format!(
        "suboxide-trigger-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(root.join("covers")).expect("fixture");
    let pool = DbConfig {
        database_url: root.join("library.sqlite").to_string_lossy().into_owned(),
        max_connections: 1,
        ..DbConfig::default()
    }
    .build_pool()
    .expect("pool");
    initialize_database(&mut pool.get().expect("connection")).expect("schema");
    MusicFolderRepository::new(pool.clone())
        .create(&NewMusicFolder {
            name: "Music".into(),
            path: root.to_string_lossy().into_owned(),
            enabled: true,
        })
        .expect("root");
    pool.get().expect("connection").batch_execute("CREATE TABLE scan_runs (completed INTEGER); CREATE TRIGGER count_scans AFTER INSERT ON settings WHEN NEW.key = 'last_scan_at' BEGIN INSERT INTO scan_runs VALUES (1); END;").expect("scan observer");
    wave(&root.join("track.wav"));
    let count = |table: &str| {
        diesel::sql_query(format!("SELECT count(*) AS count FROM {table}"))
            .get_result::<Count>(&mut pool.get().expect("connection"))
            .expect("count")
            .count
    };
    let state = ScanStateHandle::new(ScanState::new());
    let handle = AutoScanner {
        pool: pool.clone(),
        cover_art_dir: root.join("covers"),
        interval: Duration::from_secs(300),
        scan_state: state.clone(),
    }
    .start();
    wait(|| {
        if count("songs") == 1 {
            return true;
        }
        std::fs::File::open(root.join("track.wav"))
            .expect("track")
            .set_modified(SystemTime::now())
            .expect("filesystem event");
        false
    })
    .await;
    wait(|| !state.is_scanning()).await;
    let mut before_own_writes = count("scan_runs");
    tokio::time::timeout(Duration::from_secs(5), async {
        while tokio::time::timeout(
            Duration::from_millis(100),
            wait(|| count("scan_runs") != before_own_writes),
        )
        .await
        .is_ok()
        {
            before_own_writes = count("scan_runs");
        }
    })
    .await
    .expect("initial events drained");
    SettingsRepository::new(pool.clone())
        .set("unrelated", "value")
        .expect("own DB write");
    std::fs::write(root.join("covers/own.jpg"), b"cache write").expect("own artwork write");
    assert!(
        tokio::time::timeout(Duration::from_millis(500), async {
            while count("scan_runs") == before_own_writes {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .is_err(),
        "scanner reads or own writes caused another scan"
    );
    wave(&root.join("new/deep/second.wav"));
    wait(|| count("songs") == 2).await;
    handle.stop();
    tokio::time::timeout(Duration::from_secs(5), handle.shutdown_tx.closed())
        .await
        .expect("watcher stopped");
    let completed = count("scan_runs");
    wave(&root.join("after-stop.wav"));
    assert!(
        tokio::time::timeout(Duration::from_millis(100), async {
            while count("scan_runs") == completed {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .is_err(),
        "stopped watcher launched a scan"
    );
    timer_scans_pending_song(pool.clone(), &root, state).await;
    std::fs::remove_dir_all(root).expect("remove fixture");
}
