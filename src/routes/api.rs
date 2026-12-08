//! Read-only JSON for the calendar and the live price calculator (architecture §7.5).
//!
//! The browser never computes a price: calculator.js sends the form here and
//! shows the lines the server returns. The texts come from the same
//! `views::PriceSlip` the machine page renders, so the page and the live
//! calculator cannot disagree.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::Duration;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db;
use crate::errors::AppError;
use crate::format;
use crate::models::{Attachment, Machine};
use crate::routes::machines::{MonthQuery, clash, price_input};
use crate::routes::views::PriceSlip;
use crate::services::availability;
use crate::services::bookings::parse_date;
use crate::services::pricing;
use crate::state::AppState;

/// `?ot=2026-10-09&do=2026-10-15&operator=1&prikachni=3,5&km=20`
#[derive(Debug, Default, Deserialize)]
pub struct QuoteQuery {
    pub ot: Option<String>,
    #[serde(rename = "do")]
    pub to: Option<String>,
    pub operator: Option<String>,
    /// Attachment ids separated by commas.
    pub prikachni: Option<String>,
    pub km: Option<String>,
}

/// `{"ok": false, "error": "…"}` with the given status.
fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "ok": false, "error": message }))).into_response()
}

/// A database error is logged by `AppError`; the browser gets a short JSON message.
fn server_error(err: AppError) -> Response {
    tracing::error!("api: {err}");
    error(StatusCode::INTERNAL_SERVER_ERROR, "Възникна грешка. Опитайте отново след малко.")
}

/// The machine, or the JSON answer to send instead (404, or 500 when the database fails).
async fn find_machine(state: &AppState, slug: &str) -> Result<Machine, Box<Response>> {
    match db::catalog::machine_by_slug(&state.db, slug).await {
        Ok(Some(machine)) => Ok(machine),
        Ok(None) => Err(Box::new(error(StatusCode::NOT_FOUND, "Машината не е намерена."))),
        Err(e) => Err(Box::new(server_error(e.into()))),
    }
}

/// `GET /api/mashini/{slug}/zaetost?mesec=2026-10`
/// → `{"machine": …, "month": "2026-10", "days": [{"date": …, "state": "free|booked|past"}]}`.
/// Only approved and active bookings count; pending requests are not public.
pub async fn availability(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<MonthQuery>,
) -> Response {
    let machine = match find_machine(&state, &slug).await {
        Ok(machine) => machine,
        Err(response) => return *response,
    };
    let today = crate::today();
    let month = query
        .mesec
        .as_deref()
        .and_then(availability::parse_month)
        .unwrap_or_else(|| availability::first_of_month(today));
    let blocking =
        match db::bookings::blocking_spans(&state.db, machine.id, month, availability::last_of_month(month)).await {
            Ok(spans) => spans,
            Err(e) => return server_error(e.into()),
        };
    let days: Vec<Value> = availability::month_view(month, today, &blocking)
        .iter()
        .map(|day| json!({ "date": day.date.to_string(), "state": day.state.code() }))
        .collect();
    Json(json!({ "machine": machine.slug, "month": availability::month_param(month), "days": days })).into_response()
}

/// Every text of the price slip, keyed like the `data-q` attributes in
/// `partials/price_breakdown.html` (calculator.js copies them in).
fn formatted(slip: &PriceSlip) -> Value {
    let b = &slip.b;
    json!({
        "period": slip.period(),
        "weekdays": slip.weekdays_calc(),
        "weekdaysAmt": format::money(b.weekday_equipment_cents),
        "weekend": slip.weekend_calc(),
        "weekendAmt": format::money(b.weekend_equipment_cents),
        "discountLabel": slip.discount_label(),
        "discountAmt": format::money(-b.discount_cents),
        "operator": slip.operator_calc(),
        "operatorAmt": format::money(b.operator_cents),
        "transport": slip.transport_calc(),
        "transportAmt": format::money(b.transport_cents),
        "net": format::money(b.net_cents),
        "vat": format::money(b.vat_cents),
        "total": format::money(b.total_cents),
        "hint": slip.hint(),
        "submit": slip.submit_label(),
    })
}

/// `GET /api/mashini/{slug}/cena?…` → `{"ok": true, "breakdown": …, "formatted": …, "available": …}`
/// or 422 `{"ok": false, "error": "…"}`. When the period crosses a booked day,
/// `available` is false and `conflict` says which day.
pub async fn quote(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<QuoteQuery>,
) -> Response {
    let machine = match find_machine(&state, &slug).await {
        Ok(machine) => machine,
        Err(response) => return *response,
    };
    let today = crate::today();
    let unprocessable = |message: &str| error(StatusCode::UNPROCESSABLE_ENTITY, message);

    // The same checks and messages as the request form (services::bookings).
    let Some(start) = query.ot.as_deref().and_then(parse_date) else {
        return unprocessable("Изберете първия ден на наема.");
    };
    let Some(end) = query.to.as_deref().and_then(parse_date) else {
        return unprocessable("Изберете последния ден на наема.");
    };
    if start < today {
        return unprocessable("Първият ден не може да е в миналото.");
    }
    let km_text = query.km.as_deref().unwrap_or("").trim();
    let Ok(km) = (if km_text.is_empty() { Ok(0) } else { km_text.parse::<i64>() }) else {
        return unprocessable("Въведете разстоянието в цели километри.");
    };
    let with_operator = matches!(query.operator.as_deref(), Some("1" | "on" | "true"));

    // Attachments: only ones that fit this machine, with prices from the database.
    let fitting = match db::catalog::attachments_for_machine(&state.db, machine.id).await {
        Ok(list) => list,
        Err(e) => return server_error(e.into()),
    };
    let mut chosen: Vec<&Attachment> = Vec::new();
    for part in query.prikachni.as_deref().unwrap_or("").split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match part.parse::<i64>().ok().and_then(|id| fitting.iter().find(|a| a.id == id)) {
            Some(a) if !chosen.iter().any(|c| c.id == a.id) => chosen.push(a),
            Some(_) => {}
            None => return unprocessable("Тази приставка не пасва на машината."),
        }
    }

    let breakdown = match pricing::quote(&price_input(&machine, start, end, with_operator, &chosen, km)) {
        Ok(b) => b,
        Err(e) => return unprocessable(e.message()),
    };

    // Is the period free? (approved and active bookings block it)
    let blocking = match db::bookings::blocking_spans(&state.db, machine.id, start, end + Duration::days(1)).await {
        Ok(spans) => spans,
        Err(e) => return server_error(e.into()),
    };
    let conflict = clash(&blocking, start, end);

    let slip = PriceSlip::new(start, end, breakdown);
    let mut body = json!({
        "ok": true,
        "breakdown": slip.b,
        "formatted": formatted(&slip),
        "available": conflict.is_none(),
    });
    if let Some((day, message)) = conflict {
        body["conflict"] = json!({ "date": day.to_string(), "message": message });
    }
    Json(body).into_response()
}
