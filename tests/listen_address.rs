//! Exercise CLI address configuration against a running server.

use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Server {
    child: Child,
    database: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        if self.child.try_wait().expect("server status").is_none() {
            self.child.kill().expect("stop test server");
        }
        self.child.wait().expect("reap test server");
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.database.display()));
        }
    }
}

#[tokio::test]
async fn loopback_binding_works_with_default_and_explicit_serve() {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(1))
        .build()
        .expect("HTTP client");

    for explicit_serve in [false, true] {
        let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("free port");
        let port = reservation.local_addr().expect("port address").port();
        let database = std::env::temp_dir().join(format!(
            "suboxide-listen-address-{}-{port}.db",
            std::process::id()
        ));
        let mut command = Command::new(env!("CARGO_BIN_EXE_suboxide"));
        command
            .arg("--database")
            .arg(&database)
            .args(["--listen-address", "127.0.0.1", "--port", &port.to_string()])
            .env_remove("SUBOXIDE_CORS_ORIGIN")
            .env_remove("LASTFM_API_KEY")
            .env_remove("LASTFM_API_SECRET")
            .stdout(Stdio::null());
        if explicit_serve {
            command.arg("serve");
        }
        drop(reservation);
        let mut server = Server {
            child: command.spawn().expect("start server"),
            database,
        };

        let deadline = Instant::now() + Duration::from_secs(15);
        let url = format!("http://127.0.0.1:{port}/rest/ping?v=1.16.1&c=test&f=json");
        loop {
            assert!(
                server.child.try_wait().expect("server status").is_none(),
                "server exited before accepting requests"
            );
            if let Ok(response) = client.get(&url).send().await {
                assert!(response.status().is_success());
                let body = response.text().await.expect("response body");
                assert!(body.contains("subsonic-response"), "{body}");
                break;
            }
            assert!(Instant::now() < deadline, "server startup timeout");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        // A wildcard listener would prevent binding this other loopback IP.
        let other_address = TcpListener::bind((Ipv4Addr::new(127, 0, 0, 2), port))
            .expect("server must bind only the configured address");
        drop(other_address);
    }
}
