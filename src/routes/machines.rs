//! Machine page, its calendar fragment and the booking request.
//!
//! One page answers three questions (design §1.2): will the machine pass the
//! gate (front view), will it dig deep enough (side view, „За какво става“),
//! and how much will it cost (calendar + price slip). The price is always
//! computed by `services::pricing::quote` on the server: here for the first
//! render and the request, in `api.rs` for the live calculator.

use askama::Template;
use axum::Form;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{Duration, NaiveDate};
use serde::Deserialize;
use tower_sessions::Session;

use crate::auth;
use crate::db;
use crate::db::bookings::NewBooking;
use crate::errors::{AppError, error_page};
use crate::format;
use crate::models::{Attachment, Machine};
use crate::routes::page::{Flash, FormErrors, Layout, Nav, Params, render, render_status, set_flash};
use crate::routes::views::{self, CalendarMonthView, MachineCard, PriceSlip};
use crate::services::availability::{self, Availability};
use crate::services::bookings::{self, FieldError, RequestForm};
use crate::services::drawing::{self, FrontView, SideView};
use crate::services::maintenance::MaintenanceLevel;
use crate::services::pricing::{self, PriceInput};
use crate::state::AppState;

/// `?mesec=2026-10`
#[derive(Debug, Default, Deserialize)]
pub struct MonthQuery {
    pub mesec: Option<String>,
}

/// How far ahead we look for booked days (the longest rental is 90 days,
/// the calendar can be paged a year ahead).
const LOOKAHEAD_DAYS: i64 = 500;
/// The first period offered on a fresh visit: 7 days (the first discount tier).
const DEFAULT_DAYS: i64 = 7;

// ── The calculator / request form ───────────────────────────────────────────

/// The form values as the visitor typed them; kept when the page is shown
/// again with errors, and when a guest comes back after logging in.
#[derive(Debug, Clone, Default)]
pub struct BookingForm {
    pub start: String,
    pub end: String,
    pub operator: bool,
    /// Ids of the checked attachments (unknown values are kept as errors, see `bad_attachment`).
    pub attachments: Vec<i64>,
    pub bad_attachment: bool,
    pub km: String,
    pub address: String,
    pub note: String,
}

impl BookingForm {
    /// Reads `ot`, `do`, `operator`, `prikachni` (repeated), `km`, `adres`, `belezhka`.
    pub fn from_params(p: &Params) -> BookingForm {
        let mut attachments = Vec::new();
        let mut bad_attachment = false;
        for value in p.all("prikachni") {
            match value.parse::<i64>() {
                Ok(id) if !attachments.contains(&id) => attachments.push(id),
                Ok(_) => {}
                Err(_) => bad_attachment = true,
            }
        }
        BookingForm {
            start: p.get("ot").unwrap_or_default().to_string(),
            end: p.get("do").unwrap_or_default().to_string(),
            operator: p.has("operator"),
            attachments,
            bad_attachment,
            km: p.get("km").unwrap_or("0").to_string(),
            address: p.get("adres").unwrap_or_default().to_string(),
            note: p.get("belezhka").unwrap_or_default().to_string(),
        }
    }

    /// Did the visitor send the calculator (or only open the page)?
    fn is_filled(p: &Params) -> bool {
        ["ot", "do", "km", "operator", "prikachni"].iter().any(|k| p.has(k))
    }

    pub fn has_attachment(&self, id: &i64) -> bool {
        self.attachments.contains(id)
    }

    fn dates(&self) -> Option<(NaiveDate, NaiveDate)> {
        let start = bookings::parse_date(&self.start)?;
        let end = bookings::parse_date(&self.end)?;
        (end >= start).then_some((start, end))
    }

    fn km_value(&self) -> i64 {
        self.km.trim().parse::<i64>().unwrap_or(0)
    }
}

/// The price input for this machine: prices always come from the database,
/// never from the browser. `chosen` are the attachments ticked in the form.
pub fn price_input(m: &Machine, start: NaiveDate, end: NaiveDate, with_operator: bool, chosen: &[&Attachment], km: i64) -> PriceInput {
    PriceInput {
        start,
        end,
        machine_day_cents: m.price_per_day_cents,
        operator_day_cents: m.operator_price_per_day_cents,
        with_operator,
        attachment_day_cents: chosen.iter().map(|a| a.price_per_day_cents).collect(),
        delivery_km: km,
        heavy_transport: m.is_heavy(),
    }
}

/// The first booked day inside [start, end], with the message the calendar,
/// the slip and the API show: „На 19 октомври машината е заета. …“
pub fn clash(blocking: &[(NaiveDate, NaiveDate)], start: NaiveDate, end: NaiveDate) -> Option<(NaiveDate, String)> {
    let first = blocking
        .iter()
        .filter(|(s, e)| availability::overlaps(*s, *e, start, end))
        .map(|(s, _)| (*s).max(start))
        .min()?;
    Some((first, format!("На {} машината е заета. Изберете период без защриховани дни.", format::day_month(first))))
}

/// The first free week from tomorrow (searching four months ahead).
fn default_period(today: NaiveDate, blocking: &[(NaiveDate, NaiveDate)]) -> (NaiveDate, NaiveDate) {
    let length = Duration::days(DEFAULT_DAYS - 1);
    (1..120)
        .map(|i| today + Duration::days(i))
        .find(|start| clash(blocking, *start, *start + length).is_none())
        .map(|start| (start, start + length))
        .unwrap_or((today + Duration::days(1), today + Duration::days(DEFAULT_DAYS)))
}

// ── Small view structs for the page ─────────────────────────────────────────

/// The trust line next to the title: „Обслужена преди 88 моточаса“ (design §6.17).
pub struct Gauge {
    /// Share of the service interval used, for the ring (`--p`).
    pub p: String,
    pub since: String,
    pub next: String,
}

/// „За какво става“: typical jobs against the machine's digging depth (design §6.16).
pub struct FitList {
    /// Machine depth and the end of the scale in metres, for CSS (`--limit:3.8;--scale:5`).
    pub css: String,
    pub rows: Vec<FitRow>,
}

pub struct FitRow {
    pub job: &'static str,
    /// `--need:1.5`
    pub css: String,
    /// „1,5 м“
    pub depth: String,
    pub fits: bool,
    /// „Да, резерв 2,3 м“ (empty when the job is too deep).
    pub verdict: String,
    /// The lightest machine that does reach (preferably of the same class).
    pub alternative: Option<Machine>,
}

/// Typical depths of everyday jobs, in mm (design §6.16).
const JOBS: [(&str, i64); 6] = [
    ("Кабел или дренаж", 800),
    ("Основи на къща", 1_200),
    ("Канал за ВиК", 1_500),
    ("Септична яма", 2_500),
    ("Мазе", 3_000),
    ("Сутерен с дренаж", 4_200),
];

/// 2 300 мм → „2,3 м“ (always one decimal, as in the fit list).
fn meters_one_decimal(mm: i64) -> String {
    let dm = (mm + 50).div_euclid(100);
    format!("{},{}\u{a0}м", dm / 10, dm % 10)
}

/// 2 300 мм → „2.3“ for a CSS custom property.
fn css_meters(mm: i64) -> String {
    format!("{:.2}", mm as f64 / 1000.0).trim_end_matches('0').trim_end_matches('.').to_string()
}

async fn fit_list(state: &AppState, m: &Machine) -> Result<FitList, AppError> {
    // the bars run to 5 м, or a little further than a deep-digging machine reaches
    let scale_mm = ((m.dig_depth_mm + 999) / 1000 * 1000).max(5_000);
    let mut rows = Vec::new();
    for (job, need) in JOBS {
        let fits = need <= m.dig_depth_mm;
        let alternative = if fits {
            None
        } else {
            db::catalog::lightest_reaching(&state.db, need, m.category_id).await?
        };
        rows.push(FitRow {
            job,
            css: format!("--need:{}", css_meters(need)),
            depth: meters_one_decimal(need),
            fits,
            verdict: if fits { format!("Да, резерв {}", meters_one_decimal(m.dig_depth_mm - need)) } else { String::new() },
            alternative,
        });
    }
    Ok(FitList { css: format!("--limit:{};--scale:{}", css_meters(m.dig_depth_mm), css_meters(scale_mm)), rows })
}

// ── The page ────────────────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "public/machine.html")]
pub struct MachinePage {
    pub layout: Layout,
    pub machine: Machine,
    pub availability: Availability,
    pub gauge: Option<Gauge>,
    pub side: SideView,
    pub front: FrontView,
    /// „2 м“: the gate the machine passes.
    pub gate: String,
    pub narrower: Vec<Machine>,
    pub cal: CalendarMonthView,
    pub form: BookingForm,
    pub errors: FormErrors,
    pub attachments: Vec<Attachment>,
    /// The quote for the chosen period. When there is none (`slip_error`
    /// says why), a one-day placeholder is rendered hidden, so calculator.js
    /// always finds the lines it fills in.
    pub slip: PriceSlip,
    pub slip_error: Option<String>,
    /// The chosen period crosses booked days.
    pub clash: Option<String>,
    pub fit: FitList,
    pub similar: Vec<MachineCard>,
    /// `min` of the date inputs (today).
    pub min_date: String,
}

impl MachinePage {
    /// The request button works only for a valid, free period.
    pub fn can_submit(&self) -> bool {
        self.slip_error.is_none() && self.clash.is_none() && !self.layout.is_admin()
    }

    /// „Изпрати заявка за 9 октомври – 15 октомври“
    pub fn submit_label(&self) -> String {
        if self.slip_error.is_none() { self.slip.submit_label() } else { "Изпрати заявка".to_string() }
    }

    pub fn has_error(&self, field: &str) -> bool {
        self.errors.has(field)
    }
}

/// A valid one-day quote, rendered hidden when the form has no valid period.
fn placeholder_slip(m: &Machine, today: NaiveDate) -> PriceSlip {
    let b = pricing::quote(&price_input(m, today, today, false, &[], 0)).expect("a one-day pickup quote is always valid");
    PriceSlip::new(today, today, b)
}

/// Everything the page shows. `month` is the `?mesec=` of the calendar links.
async fn build_page(
    state: &AppState,
    layout: Layout,
    machine: Machine,
    mut form: BookingForm,
    errors: FormErrors,
    month: Option<&str>,
) -> Result<MachinePage, AppError> {
    let today = crate::today();
    let blocking = db::bookings::blocking_spans(&state.db, machine.id, today, today + Duration::days(LOOKAHEAD_DAYS)).await?;
    let attachments = db::catalog::attachments_for_machine(&state.db, machine.id).await?;

    // A fresh visit gets the first free week, so the slip is never empty.
    if form.start.is_empty() && form.end.is_empty() {
        let (start, end) = default_period(today, &blocking);
        form.start = start.to_string();
        form.end = end.to_string();
    }

    // The quote (services::pricing) and the availability of the chosen period.
    let mut slip = None;
    let mut slip_error = None;
    let mut clash_message = None;
    match form.dates() {
        None => {
            let both_dates = bookings::parse_date(&form.start).is_some() && bookings::parse_date(&form.end).is_some();
            slip_error = Some(if both_dates {
                pricing::PriceError::EndBeforeStart.message().to_string()
            } else {
                "Изберете първия и последния ден, за да видите цената.".to_string()
            });
        }
        Some((start, end)) => {
            let chosen: Vec<&Attachment> = attachments.iter().filter(|a| form.has_attachment(&a.id)).collect();
            match pricing::quote(&price_input(&machine, start, end, form.operator, &chosen, form.km_value())) {
                Ok(b) => slip = Some(PriceSlip::new(start, end, b)),
                Err(e) => slip_error = Some(e.message().to_string()),
            }
            if start < today {
                slip_error = Some("Първият ден не може да е в миналото.".to_string());
            }
            clash_message = clash(&blocking, start, end).map(|(_, message)| message);
        }
    }

    // Calendar: the asked month, else the month of the chosen start, never the past.
    let this_month = availability::first_of_month(today);
    let shown = month
        .and_then(availability::parse_month)
        .or_else(|| form.dates().map(|(s, _)| availability::first_of_month(s)))
        .unwrap_or(this_month)
        .max(this_month);
    let cal = CalendarMonthView::new(&machine.slug, shown, today, &blocking, form.dates());

    let service = machine.maintenance(db::service::last_inspection(&state.db, machine.id).await?, today);
    let gauge = (service.level == MaintenanceLevel::Ok).then(|| Gauge {
        p: format!("{:.3}", service.used_fraction.clamp(0.0, 1.0)),
        since: format!("Обслужена преди {}", format::engine_hours(service.since_service_hours)),
        next: format!("Следващото обслужване е след {}.", format::engine_hours(service.remaining_hours)),
    });

    let similar = db::catalog::similar_machines(&state.db, &machine, 3).await?;
    let similar = views::with_availability(&state.db, today, similar).await?;
    let narrower = db::catalog::narrower_machines(&state.db, machine.width_mm, 2).await?;
    let fit = fit_list(state, &machine).await?;

    let description = format!(
        "{} {} под наем в Пловдив: {}, копае до {}, широк {}. {} на ден без ДДС, свободни дни и цена с ДДС.",
        machine.illustration.class_label(),
        machine.name,
        format::kg(machine.weight_kg),
        format::meters(machine.dig_depth_mm),
        format::meters(machine.width_mm),
        format::money_whole(machine.price_per_day_cents),
    );
    let layout = layout.titled(&format!("{} под наем", machine.name), Nav::Catalog).described(&description);

    Ok(MachinePage {
        layout,
        availability: availability::availability(today, &blocking),
        gauge,
        side: drawing::side_view(&machine),
        front: drawing::front_view(&machine),
        gate: format::meters_short(drawing::gate_mm(machine.width_mm)),
        narrower,
        cal,
        form,
        errors,
        attachments,
        slip: slip.unwrap_or_else(|| placeholder_slip(&machine, today)),
        slip_error,
        clash: clash_message,
        fit,
        similar,
        min_date: today.to_string(),
        machine,
    })
}

/// `GET /mashini/{slug}` (`?ot=&do=&operator=&prikachni=&km=` pre-fill the calculator;
/// `prikachni` repeats, hence `Params`). The „Изчисли цена“ button (no JavaScript)
/// sends the same form here.
pub async fn show(
    State(state): State<AppState>,
    layout: Layout,
    Path(slug): Path<String>,
    Query(params): Query<Params>,
) -> Result<Response, AppError> {
    // The no-JS „Изчисли цена“ submits the whole form, CSRF token included:
    // send the browser to the same address without it, so the secret never
    // stays in the address bar, the history or a shared link.
    if params.0.iter().any(|(k, _)| k == "csrf_token") {
        let keep: Vec<String> = params
            .0
            .iter()
            .filter(|(k, _)| k != "csrf_token")
            .map(|(k, v)| format!("{k}={}", auth::encode_query_value(v)))
            .collect();
        return Ok(Redirect::to(&format!("/mashini/{slug}?{}#nalichnost", keep.join("&"))).into_response());
    }

    let machine = db::catalog::machine_by_slug(&state.db, &slug).await?.ok_or(AppError::NotFound)?;
    let form = BookingForm::from_params(&params);
    // Messages next to the fields only after the visitor sent the calculator.
    let mut errors = FormErrors::new();
    if BookingForm::is_filled(&params) {
        let request = RequestForm { start: &form.start, end: &form.end, delivery_km: &form.km, ..Default::default() };
        if let Err(list) = bookings::validate_request(&request, crate::today()) {
            // the address is checked only when the request is sent
            errors.0 = list.into_iter().filter(|e| e.field != "adres").collect();
        }
    }
    let page = build_page(&state, layout, machine, form, errors, params.get("mesec")).await?;
    render(&page)
}

/// The month grid alone (htmx swaps it when the visitor changes the month).
#[derive(Template)]
#[template(path = "partials/calendar_month.html")]
pub struct CalendarPartial {
    pub cal: CalendarMonthView,
}

/// `GET /mashini/{slug}/kalendar?mesec=2026-11` – `partials/calendar_month.html`.
pub async fn calendar(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<MonthQuery>,
) -> Result<Response, AppError> {
    let machine = db::catalog::machine_by_slug(&state.db, &slug).await?.ok_or(AppError::NotFound)?;
    let today = crate::today();
    let this_month = availability::first_of_month(today);
    // months before the current one cannot be booked, so they are not shown
    let month = query
        .mesec
        .as_deref()
        .and_then(availability::parse_month)
        .unwrap_or(this_month)
        .max(this_month);
    let blocking =
        db::bookings::blocking_spans(&state.db, machine.id, month, availability::last_of_month(month)).await?;
    let cal = CalendarMonthView::new(&machine.slug, month, today, &blocking, None);
    render(&CalendarPartial { cal })
}

/// `POST /mashini/{slug}/zayavka` – role C. A guest is sent to the login page
/// and comes back to the machine page with the form values in the query.
///
/// 1. validate the fields (services::bookings::validate_request);
/// 2. keep only attachments that fit this machine, with today's prices;
/// 3. price it on the server (services::pricing::quote) – a price sent by the
///    browser is never read;
/// 4. save it with the double-booking check (db::bookings::create_checked);
/// 5. 303 to „Моите заявки“ with the flash „Заявката е изпратена.“
pub async fn request_booking(
    State(state): State<AppState>,
    layout: Layout,
    session: Session,
    Path(slug): Path<String>,
    Form(params): Form<Params>,
) -> Result<Response, AppError> {
    let Some(user) = layout.user.clone() else {
        let keep: Vec<String> = params
            .0
            .iter()
            .filter(|(k, _)| k != "csrf_token")
            .map(|(k, v)| format!("{k}={}", auth::encode_query_value(v)))
            .collect();
        let back = format!("/mashini/{slug}?{}", keep.join("&"));
        return Ok(Redirect::to(&format!("/vhod?sled={}", auth::encode_query_value(&back))).into_response());
    };
    if user.is_admin() {
        return Ok(error_page(StatusCode::FORBIDDEN, "Нямате достъп до тази страница.", auth::CLIENT_ONLY_MESSAGE));
    }
    let machine = db::catalog::machine_by_slug(&state.db, &slug).await?.ok_or(AppError::NotFound)?;
    let form = BookingForm::from_params(&params);
    let today = crate::today();

    // 1. the fields
    let request = RequestForm {
        start: &form.start,
        end: &form.end,
        delivery_km: &form.km,
        delivery_address: &form.address,
        client_note: &form.note,
    };
    let (valid, mut errors) = match bookings::validate_request(&request, today) {
        Ok(valid) => (Some(valid), FormErrors::new()),
        Err(list) => (None, FormErrors(list)),
    };

    // 2. the attachments must be ones that fit this machine
    let fitting = db::catalog::attachments_for_machine(&state.db, machine.id).await?;
    let chosen: Vec<&Attachment> = fitting.iter().filter(|a| form.has_attachment(&a.id)).collect();
    if form.bad_attachment || chosen.len() != form.attachments.len() {
        errors.add("prikachni", "Изберете приставки от списъка за тази машина.");
    }

    let Some(valid) = valid.filter(|_| errors.is_empty()) else {
        let page = build_page(&state, layout, machine, form, errors, None).await?;
        return render_status(StatusCode::UNPROCESSABLE_ENTITY, &page);
    };

    // 3. the price, from the database prices only
    let input = price_input(&machine, valid.start, valid.end, form.operator, &chosen, valid.delivery_km);
    let price = match pricing::quote(&input) {
        Ok(price) => price,
        Err(e) => {
            errors.0.push(FieldError { field: "do", message: e.message().to_string() });
            let page = build_page(&state, layout, machine, form, errors, None).await?;
            return render_status(StatusCode::UNPROCESSABLE_ENTITY, &page);
        }
    };

    // 4. save; an approved or active booking on the same days wins
    let booking = NewBooking {
        machine_id: machine.id,
        client_id: user.id,
        start: valid.start,
        end: valid.end,
        with_operator: form.operator,
        delivery_km: valid.delivery_km,
        delivery_address: valid.delivery_address,
        client_note: valid.client_note,
        attachments: chosen.iter().map(|a| (a.id, a.price_per_day_cents)).collect(),
        price,
    };
    match db::bookings::create_checked(&state.db, &booking).await {
        Ok(id) => {
            set_flash(
                &session,
                Flash::ok(
                    "Заявката е изпратена.",
                    "Ще ви се обадим до 2 работни часа, за да я потвърдим. Дотогава статусът ѝ е „Нова“.",
                ),
            )
            .await?;
            Ok(Redirect::to(&format!("/moite-zayavki/{id}")).into_response())
        }
        Err(AppError::Conflict(message)) => {
            errors.add("ot", &message);
            let page = build_page(&state, layout, machine, form, errors, None).await?;
            render_status(StatusCode::CONFLICT, &page)
        }
        Err(other) => Err(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, m, day).unwrap()
    }

    #[test]
    fn clash_names_the_first_booked_day_in_the_period() {
        let booked = [(d(10, 19), d(10, 23)), (d(10, 28), d(10, 30))];
        let (day, message) = clash(&booked, d(10, 15), d(10, 29)).unwrap();
        assert_eq!(day, d(10, 19));
        assert_eq!(message, "На 19 октомври машината е заета. Изберете период без защриховани дни.");
        assert_eq!(clash(&booked, d(10, 21), d(10, 22)).unwrap().0, d(10, 21));
        assert!(clash(&booked, d(10, 24), d(10, 27)).is_none());
    }

    #[test]
    fn default_period_skips_booked_days() {
        let today = d(10, 8);
        assert_eq!(default_period(today, &[]), (d(10, 9), d(10, 15)));
        // booked 12–14: the first free week starts on the 15th
        assert_eq!(default_period(today, &[(d(10, 12), d(10, 14))]), (d(10, 15), d(10, 21)));
    }

    #[test]
    fn form_reads_repeated_attachments() {
        let p = Params(vec![
            ("ot".into(), "2026-10-09".into()),
            ("do".into(), "2026-10-15".into()),
            ("operator".into(), "1".into()),
            ("prikachni".into(), "3".into()),
            ("prikachni".into(), "5".into()),
            ("prikachni".into(), "3".into()),
        ]);
        let form = BookingForm::from_params(&p);
        assert_eq!(form.attachments, vec![3, 5]);
        assert!(form.operator && !form.bad_attachment);
        assert_eq!(form.km, "0");
        assert_eq!(form.dates(), Some((d(10, 9), d(10, 15))));
        let bad = BookingForm::from_params(&Params(vec![("prikachni".into(), "x".into())]));
        assert!(bad.bad_attachment);
    }

    #[test]
    fn fit_numbers() {
        assert_eq!(meters_one_decimal(3_000), "3,0\u{a0}м");
        assert_eq!(meters_one_decimal(2_300), "2,3\u{a0}м");
        assert_eq!(css_meters(3_800), "3.8");
        assert_eq!(css_meters(5_000), "5");
        assert_eq!(css_meters(800), "0.8");
    }
}
