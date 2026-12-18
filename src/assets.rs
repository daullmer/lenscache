use axum::{
    http::header,
    response::{Html, IntoResponse},
};

pub(crate) async fn login_page() -> Html<&'static str> {
    Html(include_str!("../web/login.html"))
}

pub(crate) async fn login_script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../web/login.ts"),
    )
}

pub(crate) async fn index() -> Html<&'static str> {
    Html(include_str!("../web/index.html"))
}

pub(crate) async fn script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../web/app.ts"),
    )
}

pub(crate) async fn logo() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "image/svg+xml")],
        include_str!("../web/logo.svg"),
    )
}

pub(crate) async fn css() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../web/style.css"),
    )
}
