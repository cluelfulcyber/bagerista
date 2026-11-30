//! Integration tests of the web skeleton: the home page on demo data, the
//! shared layout (role-aware header, flash, logout), error pages, static
//! files, the complete route list with its role guards, and htmx fragments.

// Money literals in tests/common are written as euros_cents: `160_00` = 160,00 €.
#![allow(clippy::inconsistent_digit_grouping)]

mod common;

use axum::Router;
use axum::extract::{Form, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing;
use bagerista::auth;
use bagerista::errors::AppError;
use bagerista::state::AppState;
use common::*;
use serde::Deserialize;
use tower_sessions::Session;

#[derive(Deserialize)]
struct LoginForm {
    email: String,
    password: String,
}

async fn form_page(session: Session) -> Result<Html<String>, AppError> {
    let token = bagerista::csrf::token(&session).await?;
    Ok(Html(format!("<input type=\"hidden\" name=\"csrf_token\" value=\"{token}\">")))
}

async fn login_post(State(state): State<AppState>, session: Session, Form(form): Form<LoginForm>) -> Response {
    match auth::authenticate(&state.db, &state.login_limiter, &form.email, &form.password).await {
        Ok(user) => match auth::log_in(&session, &state.db, user.id).await {
            Ok(()) => Redirect::to("/").into_response(),
            Err(e) => e.into_response(),
        },
        Err(e) => (StatusCode::UNPROCESSABLE_ENTITY, e.message()).into_response(),
    }
}

/// The real router plus a test login (the real `/vhod` belongs to the account feature).
async fn app_with_login() -> (Router, sqlx::SqlitePool) {
    let pool = test_db().await;
    fixture(&pool).await;
    let router = bagerista::routes::router()
        .route("/test/form", routing::get(form_page))
        .route("/test/login", routing::post(login_post));
    (wrap(router, &pool), pool)
}

#[tokio::test]
async fn home_page_is_built_from_the_database() {
    let (app, _pool) = seeded_app().await;
    let home = get(&app, "/", None).await;
    assert_eq!(home.status, StatusCode::OK);
    let body = &home.body;
    assert!(body.contains("<title>Багериста: наем на багери в Пловдив</title>"));
    assert!(body.contains("lang=\"bg\""));
    // hero sentence and ruler from the 14 seed machines
    assert!(body.contains("14 машини от 1\u{a0}120 до 30\u{a0}000\u{a0}кг"));
    assert!(body.contains("Пет класа машини"));
    assert!(body.contains("href=\"/katalog?kategoria=midibageri\""));
    assert!(body.contains("ruler__row ruler__row--current"));
    // the hero caption links the drawn machine
    assert!(body.contains("<a href=\"/mashini/kubota-kx057-6\">Kubota KX057-6</a>"));
    // price list: six rows with availability badges, VAT-switchable prices
    assert_eq!(body.matches("class=\"table__name\"").count(), 6);
    assert!(body.contains("data-net>"));
    assert!(body.contains("Целият каталог, 14 машини"));
    // site board posts to the wizard result with the default terrain
    assert!(body.contains("action=\"/pomoshtnik/rezultat\""));
    assert!(body.contains("name=\"teren\" value=\"normalen\""));
    // wizard teaser: the default answer is rendered on the server, prices from the DB
    assert!(body.contains("Най-изгоден е мини багер с тясна кофа 30\u{a0}см, от 75\u{a0}€ на ден."));
    // forms and htmx get the CSRF token; nothing is loaded from another site
    assert!(body.contains("name=\"csrf-token\""));
    assert!(body.contains("hx-headers='{\"X-CSRF-Token\": \""));
    assert!(!body.contains("https://"), "no external URLs at runtime");
    assert!(!body.contains("style=\"margin"), "no inline design styles");
}

#[tokio::test]
async fn guest_header_and_logged_in_headers() {
    let (app, _pool) = app_with_login().await;
    let guest = get(&app, "/", None).await;
    assert!(guest.body.contains(">Вход</a>"));
    assert!(!guest.body.contains("action=\"/izhod\""));

    let client = login_at(&app, "/test/form", "/test/login", CLIENT_EMAIL, CLIENT_PASSWORD).await;
    let page = get(&app, "/", Some(&client)).await;
    assert!(page.body.contains("href=\"/moite-zayavki\">Моите заявки</a>"));
    assert!(page.body.contains("action=\"/izhod\""));
    assert!(!page.body.contains(">Вход</a>"));

    let admin = login_at(&app, "/test/form", "/test/login", ADMIN_EMAIL, ADMIN_PASSWORD).await;
    let page = get(&app, "/", Some(&admin)).await;
    assert!(page.body.contains("href=\"/admin\">Администрация</a>"));

    // the admin layout: sidebar with the current item and the user's name
    let dashboard = get(&app, "/admin", Some(&admin)).await;
    assert_eq!(dashboard.status, StatusCode::OK);
    assert!(dashboard.body.contains("class=\"admin-side on-dark\""));
    assert!(dashboard.body.contains("href=\"/admin\" aria-current=\"page\">Табло</a>"));
    assert!(dashboard.body.contains("Георги Димитров"));
    assert!(dashboard.body.contains("/static/css/admin.css"));
}

#[tokio::test]
async fn logout_clears_the_session_and_leaves_a_flash() {
    let (app, _pool) = app_with_login().await;
    let client = login_at(&app, "/test/form", "/test/login", CLIENT_EMAIL, CLIENT_PASSWORD).await;
    let (_, token) = get_csrf(&app, "/test/form", Some(&client)).await;
    let out = post_form(&app, "/izhod", Some(&client), &[("csrf_token", &token)]).await;
    assert_eq!(out.status, StatusCode::SEE_OTHER);
    assert_eq!(out.location(), Some("/"));
    let cookie = out.session_cookie().unwrap_or(client);

    let home = get(&app, "/", Some(&cookie)).await;
    assert!(home.body.contains("Излязохте от профила си."));
    assert!(home.body.contains(">Вход</a>"));
    // a flash is shown only once
    let again = get(&app, "/", Some(&cookie)).await;
    assert!(!again.body.contains("Излязохте от профила си."));
}

#[tokio::test]
async fn error_pages_use_the_site_layout() {
    let (app, _pool, _fx) = test_app().await;
    let missing = get(&app, "/nyama-takava", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert!(missing.body.contains("class=\"errpage__num\">404</span>"));
    assert!(missing.body.contains("Страницата не е намерена"));
    assert!(missing.body.contains("class=\"site-footer on-dark\""));

    // htmx asked for a fragment: the error is a small alert, not a whole page
    let fragment = get_htmx(&app, "/nyama-takava", None).await;
    assert_eq!(fragment.status, StatusCode::NOT_FOUND);
    assert!(fragment.body.contains("flash flash--error"));
    assert!(!fragment.body.contains("<html"));

    // CSRF failure from the middleware renders the same template
    let forged = post_form(&app, "/izhod", None, &[]).await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);
    assert!(forged.body.contains("class=\"errpage__num\">403</span>"));
}

#[tokio::test]
async fn static_files_are_embedded() {
    let (app, _pool, _fx) = test_app().await;
    for (path, mime) in [
        ("/static/css/app.css", "text/css"),
        ("/static/css/tokens.css", "text/css"),
        ("/static/css/fonts.css", "text/css"),
        ("/static/js/htmx.min.js", "text/javascript"),
        ("/static/fonts/sofia-sans-xc-cyrillic.woff2", "font/woff2"),
        ("/static/img/machines/midi.svg", "image/svg+xml"),
        ("/favicon.ico", "image/x-icon"),
        ("/robots.txt", "text/plain"),
    ] {
        let resp = get(&app, path, None).await;
        assert_eq!(resp.status, StatusCode::OK, "{path}");
        let ctype = resp.headers.get(header::CONTENT_TYPE).unwrap().to_str().unwrap();
        assert!(ctype.starts_with(mime), "{path}: {ctype}");
    }
    let css = get(&app, "/static/css/app.css", None).await;
    assert_eq!(css.headers.get(header::CACHE_CONTROL).unwrap(), "public, max-age=86400");
    assert_eq!(get(&app, "/static/nyama.css", None).await.status, StatusCode::NOT_FOUND);
    assert_eq!(get(&app, "/media/snimki/999", None).await.status, StatusCode::NOT_FOUND);
    assert_eq!(get(&app, "/media/snimki/abc", None).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn every_route_exists_with_its_role_guard() {
    let (app, _pool) = app_with_login().await;
    // public pages
    for path in ["/", "/katalog", "/mashini/kubota-kx057-6", "/ceni", "/pomoshtnik", "/pomoshtnik/rezultat", "/za-nas", "/kontakti", "/vhod", "/registratsia"] {
        assert_eq!(get(&app, path, None).await.status, StatusCode::OK, "{path}");
    }
    // client pages: guest → login, admin → 403
    let admin = login_at(&app, "/test/form", "/test/login", ADMIN_EMAIL, ADMIN_PASSWORD).await;
    for path in ["/moite-zayavki", "/moite-zayavki/1", "/profil"] {
        let guest = get(&app, path, None).await;
        assert_eq!(guest.status, StatusCode::SEE_OTHER, "{path}");
        assert!(guest.location().unwrap().starts_with("/vhod?sled="));
        assert_eq!(get(&app, path, Some(&admin)).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    // admin pages: guest → login, client → 403, admin → 200
    let client = login_at(&app, "/test/form", "/test/login", CLIENT_EMAIL, CLIENT_PASSWORD).await;
    for path in [
        "/admin", "/admin/zayavki", "/admin/zayavki/1", "/admin/mashini", "/admin/mashini/nova", "/admin/mashini/1",
        "/admin/prikachni", "/admin/kalendar", "/admin/obsluzhvane", "/admin/klienti", "/admin/klienti/2",
    ] {
        assert_eq!(get(&app, path, None).await.status, StatusCode::SEE_OTHER, "{path}");
        assert_eq!(get(&app, path, Some(&client)).await.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(get(&app, path, Some(&admin)).await.status, StatusCode::OK, "{path}");
    }
    // a malformed id is a 404, not axum's English 400
    assert_eq!(get(&app, "/admin/zayavki/abc", Some(&admin)).await.status, StatusCode::NOT_FOUND);
    // the printable quote needs a login of any role
    assert_eq!(get(&app, "/zayavki/1/oferta", None).await.status, StatusCode::SEE_OTHER);
    assert_eq!(get(&app, "/zayavki/1/oferta", Some(&client)).await.status, StatusCode::OK);
}

#[tokio::test]
async fn guest_booking_request_goes_to_login_with_the_form_values() {
    let (app, _pool) = app_with_login().await;
    let (cookie, token) = get_csrf(&app, "/test/form", None).await;
    let resp = post_form(
        &app,
        "/mashini/kubota-kx057-6/zayavka",
        Some(&cookie),
        &[("ot", "2026-10-09"), ("do", "2026-10-15"), ("csrf_token", &token)],
    )
    .await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER);
    let location = resp.location().unwrap();
    assert!(location.starts_with("/vhod?sled=/mashini/kubota-kx057-6"), "{location}");
    assert!(location.contains("2026-10-09"));
    assert!(!location.contains(&token), "the CSRF token is not put in the URL");
}

#[tokio::test]
async fn calendar_fragment_for_htmx() {
    let (app, _pool, _fx) = test_app().await;
    let month = bagerista::services::availability::month_param(today());
    let resp = get_htmx(&app, &format!("/mashini/kubota-kx057-6/kalendar?mesec={month}"), None).await;
    assert_eq!(resp.status, StatusCode::OK);
    assert!(resp.body.contains("class=\"cal__head\""));
    assert!(resp.body.contains("cal__day--today"));
    assert!(!resp.body.contains("<html"));
    // the fixture's approved booking (today + 10 … + 12) is hatched as booked
    let booked = today() + chrono::Duration::days(10);
    let next = bagerista::services::availability::month_param(booked);
    let resp = get(&app, &format!("/mashini/kubota-kx057-6/kalendar?mesec={next}"), None).await;
    let at = resp.body.find(&format!("data-date=\"{booked}\"")).expect("day button");
    let button = &resp.body[resp.body[..at].rfind("<button").unwrap()..at];
    assert!(button.contains("cal__day--booked"), "{button}");
    assert_eq!(get(&app, "/mashini/nyama/kalendar", None).await.status, StatusCode::NOT_FOUND);
}
