//! Integration tests of the machine page: the page itself, the booking
//! request (success, double booking, validation, guest, CSRF, roles) and the
//! two JSON endpoints of the live calendar and calculator.

// Money literals are written as euros_cents: `160_00` = 160,00 €.
#![allow(clippy::inconsistent_digit_grouping)]

mod common;

use axum::Router;
use axum::extract::{Form, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing;
use bagerista::auth;
use bagerista::errors::AppError;
use bagerista::services::pricing::{self, PriceInput};
use bagerista::state::AppState;
use chrono::{Datelike, Duration, NaiveDate, Weekday};
use common::*;
use serde::Deserialize;
use sqlx::SqlitePool;
use tower_sessions::Session;

const PAGE: &str = "/mashini/kubota-kx057-6";
const REQUEST: &str = "/mashini/kubota-kx057-6/zayavka";

// ── A test login (the real /vhod belongs to the account feature) ────────────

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

async fn app() -> (Router, SqlitePool, Fixture) {
    let pool = test_db().await;
    let fx = fixture(&pool).await;
    let router = bagerista::routes::router()
        .route("/test/form", routing::get(form_page))
        .route("/test/login", routing::post(login_post));
    (wrap(router, &pool), pool, fx)
}

/// Logged-in session cookie + the CSRF token printed on the machine page.
async fn session_for(app: &Router, email: &str, password: &str) -> (String, String) {
    let cookie = login_at(app, "/test/form", "/test/login", email, password).await;
    let (cookie, token) = get_csrf(app, PAGE, Some(&cookie)).await;
    (cookie, token)
}

fn day(offset: i64) -> String {
    (today() + Duration::days(offset)).to_string()
}

async fn booking_count(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM bookings").fetch_one(pool).await.unwrap()
}

// ── The page ────────────────────────────────────────────────────────────────

#[tokio::test]
async fn machine_page_shows_drawings_calendar_and_quote() {
    let (app, _pool, _fx) = app().await;
    let page = get(&app, PAGE, None).await;
    assert_eq!(page.status, StatusCode::OK);
    let body = &page.body;
    assert!(body.contains("<title>Kubota KX057-6 под наем: Багериста</title>"));
    assert!(body.contains("<h1>Kubota KX057-6</h1>"));
    // the side view: the numeral from dig_depth_mm, the dash-dot arm, the height from height_mm
    assert!(body.contains(">3,80<tspan class=\"numeral-unit\""));
    assert!(body.contains("class=\"phantom\""));
    assert!(body.contains(">2\u{a0}500</text>"), "height dimension from the fixture's 2 500 мм");
    // the front view at the gate: 1 960 мм passes a 2 000 мм gate
    assert!(body.contains("Минава през порта от 2\u{a0}м"));
    assert!(body.contains("порта 2,00\u{a0}м"));
    // calendar, attachments, the server-rendered quote with the first free week
    assert!(body.contains("data-calendar"));
    assert!(body.contains("name=\"prikachni\""));
    assert!(body.contains("Предварителна оферта"));
    assert!(body.contains("data-q=\"total\""));
    assert!(body.contains("name=\"csrf_token\""));
    // „За какво става“: 4,2 м is too deep for 3,80 м, and there is no deeper machine
    assert!(body.contains("fit__row fit__row--no"));
    assert!(body.contains("Да, резерв 3,0\u{a0}м"));
    // similar machines: the other fixture machine
    assert!(body.contains("href=\"/mashini/kubota-kx019-4\""));
    // unknown machine → Bulgarian 404
    assert_eq!(get(&app, "/mashini/nyama-takava", None).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn query_prefills_the_calculator_and_marks_a_clash() {
    let (app, _pool, _fx) = app().await;
    // the fixture's approved booking is today + 10 … + 12
    let page = get(&app, &format!("{PAGE}?ot={}&do={}&operator=1", day(8), day(14)), None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains(&format!("value=\"{}\"", day(8))));
    assert!(page.body.contains("машината е заета. Изберете период без защриховани дни."));
    assert!(page.body.contains("data-submit disabled"), "the request button is off for a booked period");
    // the no-JS „Изчисли цена“ also sends the CSRF token: it is removed from the URL
    let resp = get(&app, &format!("{PAGE}?ot={}&csrf_token=abc", day(2)), None).await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER);
    let location = resp.location().unwrap();
    assert!(!location.contains("csrf_token"), "{location}");
    assert!(location.contains(&day(2)));
}

// ── The booking request ─────────────────────────────────────────────────────

#[tokio::test]
async fn client_sends_a_request_priced_on_the_server() {
    let (app, pool, fx) = app().await;
    let (cookie, token) = session_for(&app, CLIENT_EMAIL, CLIENT_PASSWORD).await;
    let hammer = fx.hammer_id.to_string();
    let (start, end) = (day(20), day(26));
    let resp = post_form(
        &app,
        REQUEST,
        Some(&cookie),
        &[
            ("ot", &start),
            ("do", &end),
            ("operator", "1"),
            ("prikachni", &hammer),
            ("km", "20"),
            ("adres", "с. Марково, ул. „Липа“ 4"),
            ("belezhka", "Достъп от задната улица."),
            ("total_cents", "1"), // a tampered price is ignored
            ("csrf_token", &token),
        ],
    )
    .await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER, "{}", resp.body);
    let location = resp.location().unwrap().to_string();
    assert!(location.starts_with("/moite-zayavki/"), "{location}");
    let id: i64 = location.trim_start_matches("/moite-zayavki/").parse().unwrap();

    let (status, total, client_id, km): (String, i64, i64, i64) =
        sqlx::query_as("SELECT status, total_cents, client_id, delivery_km FROM bookings WHERE id = ?")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let expected = pricing::quote(&PriceInput {
        start: start.parse().unwrap(),
        end: end.parse().unwrap(),
        machine_day_cents: 160_00,
        operator_day_cents: 150_00,
        with_operator: true,
        attachment_day_cents: vec![45_00],
        delivery_km: 20,
        heavy_transport: false,
    })
    .unwrap();
    assert_eq!(status, "new");
    assert_eq!(total, expected.total_cents);
    assert_eq!(client_id, fx.client_id);
    assert_eq!(km, 20);
    let attachments: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM booking_attachments WHERE booking_id = ? AND price_per_day_cents = 4500")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(attachments, 1);

    // the next page shows the flash once
    let home = get(&app, "/", Some(&cookie)).await;
    assert!(home.body.contains("Заявката е изпратена."));
    assert!(!get(&app, "/", Some(&cookie)).await.body.contains("Заявката е изпратена."));
}

#[tokio::test]
async fn request_overlapping_an_approved_booking_is_rejected() {
    let (app, pool, _fx) = app().await;
    let (cookie, token) = session_for(&app, CLIENT_EMAIL, CLIENT_PASSWORD).await;
    let before = booking_count(&pool).await;
    // the approved booking covers today + 10 … + 12; this request touches its last day
    let resp = post_form(&app, REQUEST, Some(&cookie), &[("ot", &day(12)), ("do", &day(15)), ("km", "0"), ("csrf_token", &token)]).await;
    assert_eq!(resp.status, StatusCode::CONFLICT);
    assert!(resp.body.contains("Машината вече е заета в избрания период. Изберете други дати."));
    assert!(resp.body.contains(&format!("value=\"{}\"", day(12))), "the form keeps the values");
    assert_eq!(booking_count(&pool).await, before, "nothing was saved");

    // the day after the approved booking is free
    let resp = post_form(&app, REQUEST, Some(&cookie), &[("ot", &day(13)), ("do", &day(15)), ("csrf_token", &token)]).await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER);
    assert_eq!(booking_count(&pool).await, before + 1);
}

#[tokio::test]
async fn invalid_request_is_shown_again_with_messages() {
    let (app, pool, fx) = app().await;
    let (cookie, token) = session_for(&app, CLIENT_EMAIL, CLIENT_PASSWORD).await;
    let before = booking_count(&pool).await;

    // last day before the first day, delivery without an address
    let resp = post_form(&app, REQUEST, Some(&cookie), &[("ot", &day(20)), ("do", &day(18)), ("km", "30"), ("adres", ""), ("csrf_token", &token)]).await;
    assert_eq!(resp.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(resp.body.contains("Проверете 2 полета"));
    assert!(resp.body.contains("Крайната дата е преди началната."));
    assert!(resp.body.contains("Въведете адреса на обекта, за да докараме машината."));
    assert!(resp.body.contains("id=\"f-do\" name=\"do\""));
    assert!(resp.body.contains("aria-invalid=\"true\" aria-describedby=\"f-do-err\""));

    // a first day in the past, too far, an attachment of another machine
    let resp = post_form(
        &app,
        REQUEST,
        Some(&cookie),
        &[("ot", &day(-1)), ("do", &day(2)), ("km", "151"), ("prikachni", "999"), ("csrf_token", &token)],
    )
    .await;
    assert_eq!(resp.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(resp.body.contains("Първият ден не може да е в миналото."));
    assert!(resp.body.contains("Доставяме до 150 км от базата."));
    assert!(resp.body.contains("Изберете приставки от списъка за тази машина."));

    // no dates at all
    let resp = post_form(&app, REQUEST, Some(&cookie), &[("prikachni", &fx.hammer_id.to_string()), ("csrf_token", &token)]).await;
    assert_eq!(resp.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(resp.body.contains("Изберете първия ден на наема."));
    assert_eq!(booking_count(&pool).await, before);
}

#[tokio::test]
async fn guest_is_sent_to_login_keeping_the_values() {
    let (app, pool, _fx) = app().await;
    let (cookie, token) = get_csrf(&app, PAGE, None).await;
    let before = booking_count(&pool).await;
    let resp = post_form(&app, REQUEST, Some(&cookie), &[("ot", &day(20)), ("do", &day(22)), ("operator", "1"), ("csrf_token", &token)]).await;
    assert_eq!(resp.status, StatusCode::SEE_OTHER);
    let location = resp.location().unwrap();
    assert!(location.starts_with("/vhod?sled=/mashini/kubota-kx057-6%3F"), "{location}");
    assert!(location.contains(&day(20)) && location.contains("operator"));
    assert!(!location.contains(&token));
    assert_eq!(booking_count(&pool).await, before);
}

#[tokio::test]
async fn request_needs_the_csrf_token_and_a_client() {
    let (app, pool, _fx) = app().await;
    let (cookie, token) = session_for(&app, CLIENT_EMAIL, CLIENT_PASSWORD).await;
    let before = booking_count(&pool).await;
    let fields = [("ot", day(20)), ("do", day(22))];
    let fields: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();

    // no token, a wrong token → 403, nothing saved
    let resp = post_form(&app, REQUEST, Some(&cookie), &fields).await;
    assert_eq!(resp.status, StatusCode::FORBIDDEN);
    let mut wrong = fields.clone();
    wrong.push(("csrf_token", "0000"));
    assert_eq!(post_form(&app, REQUEST, Some(&cookie), &wrong).await.status, StatusCode::FORBIDDEN);
    assert_eq!(booking_count(&pool).await, before);

    // the right token → 303
    let mut right = fields.clone();
    right.push(("csrf_token", &token));
    assert_eq!(post_form(&app, REQUEST, Some(&cookie), &right).await.status, StatusCode::SEE_OTHER);

    // an admin cannot send requests (and the page tells them so)
    let (admin, admin_token) = session_for(&app, ADMIN_EMAIL, ADMIN_PASSWORD).await;
    let page = get(&app, PAGE, Some(&admin)).await;
    assert!(page.body.contains("Заявки изпращат само клиентите"));
    let mut as_admin = fields.clone();
    as_admin.push(("csrf_token", &admin_token));
    assert_eq!(post_form(&app, REQUEST, Some(&admin), &as_admin).await.status, StatusCode::FORBIDDEN);
}

// ── JSON API ────────────────────────────────────────────────────────────────

/// The first Friday at least 20 days ahead (so a week has its weekend).
fn next_friday() -> NaiveDate {
    let mut d = today() + Duration::days(20);
    while d.weekday() != Weekday::Fri {
        d += Duration::days(1);
    }
    d
}

#[tokio::test]
async fn price_api_returns_the_server_quote() {
    let (app, _pool, fx) = app().await;
    let start = next_friday();
    let end = start + Duration::days(6);
    let url = format!("/api/mashini/kubota-kx057-6/cena?ot={start}&do={end}&operator=1&prikachni={}&km=20", fx.hammer_id);
    let resp = get(&app, &url, None).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    let json: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
    // architecture §4.4: the reference example (Fri–Thu, operator, hammer, 20 км)
    assert_eq!(json["ok"], true);
    assert_eq!(json["available"], true);
    assert_eq!(json["breakdown"]["total_cents"], 277_320);
    assert_eq!(json["formatted"]["total"], "2\u{a0}773,20\u{a0}€");
    assert_eq!(json["formatted"]["weekend"], "2 × 102,50\u{a0}€ (50\u{a0}%)");

    // over the approved booking: priced, but not available
    let url = format!("/api/mashini/kubota-kx057-6/cena?ot={}&do={}", day(9), day(11));
    let json: serde_json::Value = serde_json::from_str(&get(&app, &url, None).await.body).unwrap();
    assert_eq!(json["available"], false);
    assert_eq!(json["conflict"]["date"], day(10));

    // errors are 422 with a Bulgarian message
    for (query, message) in [
        (format!("ot={}&do={}", day(5), day(3)), "Крайната дата е преди началната."),
        (format!("ot={}", day(5)), "Изберете последния ден на наема."),
        (format!("ot={}&do={}&km=200", day(5), day(6)), "Доставяме до 150 км от базата."),
        (format!("ot={}&do={}&prikachni=999", day(5), day(6)), "Тази приставка не пасва на машината."),
    ] {
        let resp = get(&app, &format!("/api/mashini/kubota-kx057-6/cena?{query}"), None).await;
        assert_eq!(resp.status, StatusCode::UNPROCESSABLE_ENTITY, "{query}");
        let json: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(json["ok"], false);
        assert_eq!(json["error"], message);
    }
    assert_eq!(get(&app, "/api/mashini/nyama/cena", None).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn availability_api_marks_booked_and_past_days() {
    let (app, _pool, _fx) = app().await;
    let booked = today() + Duration::days(10);
    let month = bagerista::services::availability::month_param(booked);
    let resp = get(&app, &format!("/api/mashini/kubota-kx057-6/zaetost?mesec={month}"), None).await;
    assert_eq!(resp.status, StatusCode::OK);
    let json: serde_json::Value = serde_json::from_str(&resp.body).unwrap();
    assert_eq!(json["machine"], "kubota-kx057-6");
    assert_eq!(json["month"], month);
    let state_of = |date: NaiveDate| {
        json["days"].as_array().unwrap().iter().find(|d| d["date"] == date.to_string()).map(|d| d["state"].clone())
    };
    assert_eq!(state_of(booked), Some(serde_json::json!("booked")));
    // the other machine is free on the same day
    let other = get(&app, &format!("/api/mashini/kubota-kx019-4/zaetost?mesec={month}"), None).await;
    assert!(!other.body.contains("booked"));
    // this month: yesterday is past (unless today is the 1st)
    if today().day() > 1 {
        let this = bagerista::services::availability::month_param(today());
        let json: serde_json::Value =
            serde_json::from_str(&get(&app, &format!("/api/mashini/kubota-kx057-6/zaetost?mesec={this}"), None).await.body).unwrap();
        assert_eq!(json["days"][0]["state"], "past");
    }
}
