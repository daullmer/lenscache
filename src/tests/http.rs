use axum::http::{header, StatusCode};
use sha2::{Digest, Sha256};
use std::{fs, time::Duration};

use super::common::setup;
use crate::{db, server::router, state::jobs};

#[tokio::test]
async fn authentication_and_origin_are_required() {
    use axum::body::Body;
    use http::Request;
    use tower::ServiceExt;
    let (_dir, mut app, _) = setup();
    app.password_hash = Sha256::digest(b"strong-test-password").into();
    let service = router(app);
    let missing = Request::builder()
        .uri("/api/jobs")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        service.clone().oneshot(missing).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let missing = Request::builder()
        .uri("/api/source-preview")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        service.clone().oneshot(missing).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let cross_site = Request::builder()
        .method("POST")
        .uri("/api/import")
        .header("host", "nas.example")
        .header("origin", "https://evil.example")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"folder":"test"}"#))
        .unwrap();
    assert_eq!(
        service.clone().oneshot(cross_site).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let login = Request::builder()
        .method("POST")
        .uri("/api/login")
        .header("host", "nas.example")
        .header("origin", "https://nas.example")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"password":"strong-test-password"}"#))
        .unwrap();
    let response = service.clone().oneshot(login).await.unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let valid = Request::builder()
        .uri("/api/jobs")
        .header("cookie", cookie)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        service.clone().oneshot(valid).await.unwrap().status(),
        StatusCode::OK
    );
    let preview = Request::builder()
        .uri("/api/source-preview")
        .header("cookie", cookie)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        service.clone().oneshot(preview).await.unwrap().status(),
        StatusCode::OK
    );
    let logout = Request::builder()
        .method("POST")
        .uri("/api/logout")
        .header("host", "nas.example")
        .header("origin", "https://nas.example")
        .header("cookie", cookie)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        service.clone().oneshot(logout).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    let revoked = Request::builder()
        .uri("/api/jobs")
        .header("cookie", cookie)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        service.oneshot(revoked).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn repeated_failed_logins_are_throttled() {
    use axum::body::Body;
    use http::Request;
    use tower::ServiceExt;
    let (_dir, mut app, _) = setup();
    app.password_hash = Sha256::digest(b"strong-test-password").into();
    let service = router(app);
    for attempt in 0..6 {
        let request = Request::builder()
            .method("POST")
            .uri("/api/login")
            .header("host", "nas.example")
            .header("origin", "https://nas.example")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"password":"wrong"}"#))
            .unwrap();
        let expected = if attempt < 5 {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::TOO_MANY_REQUESTS
        };
        assert_eq!(
            service.clone().oneshot(request).await.unwrap().status(),
            expected
        );
    }
}

#[tokio::test]
async fn authenticated_import_runs_in_background() {
    use axum::body::Body;
    use http::Request;
    use tower::ServiceExt;
    let (_dir, mut app, id) = setup();
    db::finish(&app.db.lock().unwrap(), id, "failed", "").unwrap();
    app.password_hash = Sha256::digest(b"strong-test-password").into();
    fs::write(app.source.join("DCIM/100FUJI/picture.JPG"), b"image").unwrap();
    let service = router(app.clone());
    let login = Request::builder()
        .method("POST")
        .uri("/api/login")
        .header("host", "nas.example")
        .header("origin", "https://nas.example")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"password":"strong-test-password"}"#))
        .unwrap();
    let response = service.clone().oneshot(login).await.unwrap();
    let cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let request = Request::builder()
        .method("POST")
        .uri("/api/import")
        .header("host", "nas.example")
        .header("origin", "https://nas.example")
        .header("cookie", cookie)
        .header("content-type", "application/json")
        .body(Body::from(r#"{"folder":"2026-12-17_Test"}"#))
        .unwrap();
    assert_eq!(
        service.oneshot(request).await.unwrap().status(),
        StatusCode::ACCEPTED
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let status = jobs(&app.db.lock().unwrap()).unwrap()[0].status.clone();
            if status != "running" {
                assert_eq!(status, "completed");
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        fs::read(app.destination.join("2026-12-17_Test/other/picture.JPG")).unwrap(),
        b"image"
    );
}
