use std::collections::BTreeMap;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Form, Query, State};
use axum::http::{Method, Request, StatusCode, header};
use axum::routing::get;
use axum::{Json, Router};
use diesel::RunQueryDsl;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tower::ServiceExt;

use crate::app::{AppState, CorsConfig, create_router};
use crate::crypto::password::hash_password;
use crate::db::{DbConfig, DbPool, NewUser, UserRepository, initialize_database};
use crate::lastfm::LastFmClient;

const TOKEN: &str = "approved token&";
const SESSION: &str = "lastfm-session-secret";
const API_SECRET: &str = "application-secret";

type Parameters = BTreeMap<String, String>;

struct MockLastFm {
    client: LastFmClient,
    requests: mpsc::UnboundedReceiver<Parameters>,
    task: JoinHandle<()>,
}

impl MockLastFm {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let (sender, requests) = mpsc::unbounded_channel();
        let router = Router::new()
            .route("/", get(mock_get).post(mock_post))
            .with_state(sender);
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            client: LastFmClient::with_api_url("application-key".into(), API_SECRET.into(), &url)
                .unwrap(),
            requests,
            task,
        }
    }

    async fn next_request(&mut self) -> Parameters {
        tokio::time::timeout(Duration::from_secs(2), self.requests.recv())
            .await
            .expect("Last.fm request must arrive")
            .expect("mock must stay available")
    }
}

impl Drop for MockLastFm {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn mock_get(
    State(sender): State<mpsc::UnboundedSender<Parameters>>,
    Query(params): Query<Parameters>,
) -> Json<Value> {
    mock_response(&sender, params)
}

async fn mock_post(
    State(sender): State<mpsc::UnboundedSender<Parameters>>,
    Form(params): Form<Parameters>,
) -> Json<Value> {
    mock_response(&sender, params)
}

fn mock_response(sender: &mpsc::UnboundedSender<Parameters>, params: Parameters) -> Json<Value> {
    let response = match params["method"].as_str() {
        "auth.getToken" => json!({"token": TOKEN}),
        "auth.getSession" if params["token"] == TOKEN => {
            json!({"session": {"name": "listener", "key": SESSION, "subscriber": 0}})
        }
        "auth.getSession" if params["token"] == "malformed" => json!({}),
        "auth.getSession" => {
            json!({"error": 14, "message": format!("{API_SECRET} {SESSION}")})
        }
        "track.scrobble" => json!({"scrobbles": {"@attr": {"ignored": "0"}}}),
        other => panic!("unexpected Last.fm method: {other}"),
    };
    sender.send(params).unwrap();
    Json(response)
}

struct TestApp {
    router: Router,
    users: UserRepository,
    alice: i32,
    bob: i32,
    pool: DbPool,
}

impl TestApp {
    fn new(client: LastFmClient) -> Self {
        let pool = DbConfig {
            max_connections: 1,
            ..DbConfig::new(":memory:")
        }
        .build_pool()
        .unwrap();
        initialize_database(&mut pool.get().unwrap()).unwrap();
        let users = UserRepository::new(pool.clone());
        let password = hash_password("test").unwrap();
        let alice = users
            .create(&NewUser::regular("alice", &password, "test"))
            .unwrap()
            .id;
        let bob = users
            .create(&NewUser::regular("bob", &password, "test"))
            .unwrap()
            .id;
        users.set_api_key(alice, Some("alice-key")).unwrap();
        users
            .set_lastfm_session_key(bob, Some("bob-session"))
            .unwrap();
        Self {
            router: create_router(AppState::new(pool.clone(), client), &CorsConfig::default()),
            users,
            alice,
            bob,
            pool,
        }
    }

    async fn request(&self, method: Method, endpoint: &str, extra: &str) -> String {
        let params = format!("apiKey=alice-key&v=1.16.1&c=test&{extra}");
        let builder = Request::builder().method(method.clone());
        let request = if method == Method::POST {
            builder
                .uri(format!("/rest/{endpoint}"))
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(params))
        } else {
            builder
                .uri(format!("/rest/{endpoint}?{params}"))
                .body(Body::empty())
        }
        .unwrap();
        self.send(request).await
    }

    async fn send(&self, request: Request<Body>) -> String {
        let response = self.router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let body = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(!body.contains(API_SECRET), "API secret leaked: {body}");
        assert!(!body.contains(SESSION), "session key leaked: {body}");
        body
    }

    fn seed_song(&self) {
        let mut connection = self.pool.get().unwrap();
        diesel::sql_query(
            "INSERT INTO music_folders (id, name, path) VALUES (1, 'Music', '/music')",
        )
        .execute(&mut connection)
        .unwrap();
        diesel::sql_query(
            "INSERT INTO songs (id, title, artist_name, music_folder_id, path,
            parent_path, content_type, suffix) VALUES
            (1, 'Track', 'Artist', 1, '/music/track.flac', '/music', 'audio/flac', 'flac')",
        )
        .execute(&mut connection)
        .unwrap();
    }
}

fn response(body: &str) -> Value {
    serde_json::from_str::<Value>(body).unwrap()["subsonic-response"].clone()
}

#[tokio::test]
async fn disabled_integration_still_advertises_status_and_allows_unlink() {
    let app = TestApp::new(LastFmClient::new(String::new(), String::new()).unwrap());
    app.users
        .set_lastfm_session_key(app.alice, Some(SESSION))
        .unwrap();
    let discovery = response(
        &app.request(Method::GET, "getOpenSubsonicExtensions", "f=json")
            .await,
    );
    assert!(discovery["openSubsonicExtensions"].as_array().unwrap().iter()
        .any(|extension| extension == &json!({"name": "lastFmAccountLinking", "versions": [1]})));
    let status = response(&app.request(Method::GET, "getLastFmStatus", "f=json").await);
    assert_eq!(
        status["lastFmStatus"],
        json!({"configured": false, "linked": true})
    );
    for (endpoint, extra) in [
        ("startLastFmLink", ""),
        ("completeLastFmLink", "token=test"),
    ] {
        let error = response(
            &app.request(Method::POST, endpoint, &format!("f=json&{extra}"))
                .await,
        );
        assert_eq!(error["status"], "failed");
        assert_eq!(error["error"]["code"], 0);
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains("not configured")
        );
    }
    let unlinked = app.request(Method::POST, "unlinkLastFm.view", "").await;
    assert!(unlinked.contains("status=\"ok\""));
    assert_eq!(app.users.get_lastfm_session_key(app.alice).unwrap(), None);
    assert_eq!(
        app.users
            .get_lastfm_session_key(app.bob)
            .unwrap()
            .as_deref(),
        Some("bob-session")
    );
}

#[tokio::test]
async fn browser_linking_uses_the_callers_session_for_scrobbling() {
    let mut lastfm = MockLastFm::start().await;
    let app = TestApp::new(lastfm.client.clone());
    app.seed_song();
    let start = response(
        &app.request(Method::POST, "startLastFmLink.view", "f=json")
            .await,
    );
    assert_eq!(start["lastFmLink"]["token"], TOKEN);
    let url =
        reqwest::Url::parse(start["lastFmLink"]["authorizationUrl"].as_str().unwrap()).unwrap();
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.host_str(), Some("www.last.fm"));
    assert_eq!(url.path(), "/api/auth/");
    let query: Parameters = url
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    assert_eq!(query["token"], TOKEN);
    assert_eq!(query["api_key"], "application-key");
    let request = lastfm.next_request().await;
    assert_eq!(request["method"], "auth.getToken");
    assert_eq!(request["api_key"], "application-key");
    assert_eq!(request["format"], "json");
    assert!(!request["api_sig"].is_empty());
    let extra = format!("f=json&token={}&username=bob", urlencoding::encode(TOKEN));
    let linked = response(
        &app.request(Method::GET, "completeLastFmLink.view", &extra)
            .await,
    );
    assert_eq!(linked["status"], "ok");
    assert!(linked.get("session").is_none());
    let request = lastfm.next_request().await;
    assert_eq!(request["method"], "auth.getSession");
    assert_eq!(request["token"], TOKEN);
    assert_eq!(
        app.users
            .get_lastfm_session_key(app.alice)
            .unwrap()
            .as_deref(),
        Some(SESSION)
    );
    assert_eq!(
        app.users
            .get_lastfm_session_key(app.bob)
            .unwrap()
            .as_deref(),
        Some("bob-session")
    );
    let status = app.request(Method::GET, "getLastFmStatus.view", "").await;
    assert!(status.contains("<lastFmStatus configured=\"true\" linked=\"true\""));
    let scrobble = response(
        &app.request(Method::POST, "scrobble", "f=json&id=1&time=1704067200000")
            .await,
    );
    assert_eq!(scrobble["status"], "ok");
    let request = lastfm.next_request().await;
    assert_eq!(request["method"], "track.scrobble");
    assert_eq!(request["sk"], SESSION);
    assert_eq!(request["artist"], "Artist");
    assert_eq!(request["track"], "Track");
    assert_eq!(request["timestamp"], "1704067200");
    assert_eq!(
        response(
            &app.request(Method::POST, "unlinkLastFm", "f=json&username=bob")
                .await
        )["status"],
        "ok"
    );
    assert_eq!(app.users.get_lastfm_session_key(app.alice).unwrap(), None);
    assert_eq!(
        app.users
            .get_lastfm_session_key(app.bob)
            .unwrap()
            .as_deref(),
        Some("bob-session")
    );
    assert_eq!(
        response(&app.request(Method::GET, "scrobble", "f=json&id=1").await)["status"],
        "ok"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), lastfm.requests.recv())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn extension_routes_support_both_methods_paths_and_formats() {
    let lastfm = MockLastFm::start().await;
    let app = TestApp::new(lastfm.client.clone());
    for method in [Method::GET, Method::POST] {
        for suffix in ["", ".view"] {
            for format in ["f=json", "f=xml"] {
                for endpoint in [
                    "getLastFmStatus",
                    "startLastFmLink",
                    "completeLastFmLink",
                    "unlinkLastFm",
                ] {
                    let params = format!("{format}&token={}", urlencoding::encode(TOKEN));
                    let body = app
                        .request(method.clone(), &format!("{endpoint}{suffix}"), &params)
                        .await;
                    if format == "f=json" {
                        assert_eq!(response(&body)["status"], "ok", "{body}");
                    } else {
                        assert!(body.contains("<subsonic-response"), "{body}");
                        assert!(body.contains("status=\"ok\""), "{body}");
                        if endpoint == "startLastFmLink" {
                            assert!(body.contains("<lastFmLink token=\"approved token&amp;\" authorizationUrl=\"https://"), "{body}");
                        }
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn failed_authorization_preserves_existing_connection_and_masks_upstream_errors() {
    let mut lastfm = MockLastFm::start().await;
    let app = TestApp::new(lastfm.client.clone());
    app.users
        .set_lastfm_session_key(app.alice, Some("existing-session"))
        .unwrap();
    for token in ["invalid", "malformed"] {
        let body = app
            .request(
                Method::POST,
                "completeLastFmLink",
                &format!("f=json&token={token}"),
            )
            .await;
        assert_eq!(response(&body)["error"]["code"], 0);
        assert_eq!(
            app.users
                .get_lastfm_session_key(app.alice)
                .unwrap()
                .as_deref(),
            Some("existing-session")
        );
        assert_eq!(lastfm.next_request().await["token"], token);
    }
    for extra in ["f=json", "f=json&token="] {
        let body = app
            .request(Method::GET, "completeLastFmLink.view", extra)
            .await;
        assert_eq!(response(&body)["error"]["code"], 10);
    }
    for endpoint in [
        "getLastFmStatus",
        "startLastFmLink",
        "completeLastFmLink",
        "unlinkLastFm",
    ] {
        let request = Request::builder()
            .uri(format!(
                "/rest/{endpoint}?v=1.16.1&c=test&f=json&token=test"
            ))
            .body(Body::empty())
            .unwrap();
        assert_eq!(response(&app.send(request).await)["status"], "failed");
    }
    assert!(lastfm.requests.try_recv().is_err());
}

#[tokio::test]
async fn unavailable_lastfm_returns_protocol_errors() {
    let client =
        LastFmClient::with_api_url("key".into(), API_SECRET.into(), "http://127.0.0.1:0/").unwrap();
    let app = TestApp::new(client);
    for endpoint in ["startLastFmLink", "completeLastFmLink"] {
        let body = app
            .request(Method::GET, endpoint, "f=json&token=test")
            .await;
        assert_eq!(response(&body)["status"], "failed");
        assert_eq!(response(&body)["error"]["code"], 0);
    }
}
