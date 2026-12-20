//! Account linking for the `lastFmAccountLinking` extension.

use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use super::util;
use crate::api::auth::{SubsonicContext, SubsonicQuery};
use crate::api::response::SubsonicResponse;
use crate::db::UserRepository;
use crate::lastfm::LastFmError;
use crate::models::user::{LastFmLinkResponse, LastFmStatusResponse};

/// GET/POST /rest/getLastFmStatus[.view]
pub async fn get_lastfm_status(auth: SubsonicContext) -> impl IntoResponse {
    SubsonicResponse::lastfm_status(
        auth.format,
        LastFmStatusResponse {
            configured: auth.music().lastfm().is_configured(),
            linked: auth.user.has_lastfm(),
        },
    )
}

/// GET/POST /rest/startLastFmLink[.view]
pub async fn start_lastfm_link(auth: SubsonicContext) -> Response {
    let client = auth.music().lastfm();
    let api_key = match client.api_key() {
        Ok(api_key) => api_key,
        Err(error) => return lastfm_error(&auth, &error),
    };
    let token = match client.get_token().await {
        Ok(token) => token,
        Err(error) => return lastfm_error(&auth, &error),
    };
    let authorization_url = format!(
        "https://www.last.fm/api/auth/?api_key={}&token={}",
        urlencoding::encode(api_key),
        urlencoding::encode(&token),
    );
    SubsonicResponse::lastfm_link(
        auth.format,
        LastFmLinkResponse {
            token,
            authorization_url,
        },
    )
    .into_response()
}

/// Last.fm authorization token returned by `startLastFmLink`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CompleteLastFmLinkParams {
    pub token: Option<String>,
}

/// GET/POST /rest/completeLastFmLink[.view]
pub async fn complete_lastfm_link(
    SubsonicQuery(params): SubsonicQuery<CompleteLastFmLinkParams>,
    auth: SubsonicContext,
) -> Response {
    let Some(token) = params.token.as_deref().filter(|token| !token.is_empty()) else {
        return util::missing_param(&auth, "token");
    };
    let session = match auth.music().lastfm().get_session(token).await {
        Ok(session) => session,
        Err(error) => return lastfm_error(&auth, &error),
    };
    save_session_key(&auth, Some(session.key)).await
}

/// GET/POST /rest/unlinkLastFm[.view]
pub async fn unlink_lastfm(auth: SubsonicContext) -> Response {
    save_session_key(&auth, None).await
}

async fn save_session_key(auth: &SubsonicContext, key: Option<String>) -> Response {
    let users = UserRepository::new(auth.pool().clone());
    let user_id = auth.user.id;
    match util::run_blocking(move || users.set_lastfm_session_key(user_id, key.as_deref())).await {
        Ok(true) => SubsonicResponse::empty(auth.format).into_response(),
        Ok(false) => util::not_found(auth, "User not found"),
        Err(error) => util::api_error(auth, &error),
    }
}

fn lastfm_error(auth: &SubsonicContext, error: &LastFmError) -> Response {
    let message = if matches!(error, LastFmError::Config(_)) {
        "Last.fm integration is not configured"
    } else {
        "Last.fm authorization failed"
    };
    util::service_error(auth, message)
}

#[cfg(test)]
mod tests;
