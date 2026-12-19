use axum::{
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tracing::{error, warn};

use crate::state::{App, LoginAttempts};

pub(crate) async fn authenticate(State(app): State<App>, request: Request, next: Next) -> Response {
    if request.method() != http::Method::GET && request.method() != http::Method::HEAD {
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok());
        let origin = request
            .headers()
            .get(header::ORIGIN)
            .and_then(|h| h.to_str().ok());
        let same_origin = origin
            .and_then(|value| value.parse::<http::Uri>().ok())
            .filter(|uri| matches!(uri.scheme_str(), Some("https") | Some("http")))
            .and_then(|uri| uri.authority().map(|authority| authority.to_string()))
            .as_deref()
            == host;
        if host.is_none() || origin.is_none() || !same_origin {
            warn!("Rejected request: origin does not match host");
            return (StatusCode::FORBIDDEN, "Origin mismatch").into_response();
        }
    }
    let path = request.uri().path();
    let public = matches!(
        path,
        "/login" | "/login.js" | "/style.css" | "/logo.svg" | "/api/login"
    );
    if !public && !valid_session(&app, request.headers()) {
        if path == "/" {
            return axum::response::Redirect::to("/login").into_response();
        }
        return (StatusCode::UNAUTHORIZED, "Authentication required").into_response();
    }
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'self'; frame-ancestors 'none'; base-uri 'none'"),
    );
    response
}

pub(crate) fn session_token(headers: &http::HeaderMap) -> Option<&str> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|part| {
            let (key, value) = part.trim().split_once('=')?;
            (key == "importer_session").then_some(value)
        })
}

pub(crate) fn valid_session(app: &App, headers: &http::HeaderMap) -> bool {
    let Some(token) = session_token(headers) else {
        return false;
    };
    match app.sessions.lock() {
        Ok(mut sessions) => {
            sessions.retain(|_, expiry| *expiry > Instant::now());
            sessions.contains_key(token)
        }
        Err(error) => {
            error!(%error, "Failed to lock sessions");
            false
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct LoginRequest {
    password: String,
}

pub(crate) async fn login(State(app): State<App>, Json(input): Json<LoginRequest>) -> Response {
    let mut attempts = match app.login_attempts.lock() {
        Ok(attempts) => attempts,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Login unavailable").into_response(),
    };
    if let Some(until) = attempts.blocked_until {
        if until > Instant::now() {
            warn!("Login rejected: temporarily rate limited");
            return (
                StatusCode::TOO_MANY_REQUESTS,
                "Too many attempts; try again in a minute",
            )
                .into_response();
        }
        *attempts = LoginAttempts::default();
    }
    let hash: [u8; 32] = Sha256::digest(input.password.as_bytes()).into();
    if !bool::from(hash.ct_eq(&app.password_hash)) {
        attempts.failures += 1;
        warn!("Login rejected: incorrect password");
        if attempts.failures >= 5 {
            attempts.blocked_until = Some(Instant::now() + Duration::from_secs(60));
        }
        return (StatusCode::UNAUTHORIZED, "Incorrect password").into_response();
    }
    *attempts = LoginAttempts::default();
    drop(attempts);
    let mut bytes = [0; 32];
    if getrandom::fill(&mut bytes).is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Cannot create session").into_response();
    }
    let token = URL_SAFE_NO_PAD.encode(bytes);
    let mut sessions = match app.sessions.lock() {
        Ok(sessions) => sessions,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Login unavailable").into_response(),
    };
    sessions.retain(|_, expiry| *expiry > Instant::now());
    if sessions.len() >= 128 {
        return (StatusCode::SERVICE_UNAVAILABLE, "Too many active sessions").into_response();
    }
    sessions.insert(
        token.clone(),
        Instant::now() + Duration::from_secs(12 * 60 * 60),
    );
    let secure = if app.secure_cookie { "; Secure" } else { "" };
    let cookie = format!(
        "importer_session={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=43200{secure}"
    );
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response()
}

pub(crate) async fn logout(State(app): State<App>, headers: http::HeaderMap) -> Response {
    if let Some(token) = session_token(&headers) {
        match app.sessions.lock() {
            Ok(mut sessions) => {
                sessions.remove(token);
            }
            Err(error) => {
                error!(%error, "Failed to lock sessions");
                return (StatusCode::INTERNAL_SERVER_ERROR, "Logout failed").into_response();
            }
        }
    }
    (
        StatusCode::NO_CONTENT,
        [(
            header::SET_COOKIE,
            "importer_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0",
        )],
    )
        .into_response()
}
