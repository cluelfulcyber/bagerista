//! Public information pages: home, prices („Цени и условия“), about, contacts.
//!
//! `home` is the reference example of how a page is built (see `page.rs`):
//! the handler loads data through `db::*`, shapes it into small view structs
//! and renders `templates/public/home.html`, which extends `base.html`.
//! The category ruler and the same-scale line-up are built here and reused
//! by the catalogue and the „За нас“ page.

use askama::Template;
use axum::extract::State;
use axum::response::Response;
use chrono::{Datelike, Duration, NaiveDate, Weekday};

use crate::db;
use crate::db::catalog::{CatalogFilter, CategoryStats, FleetSummary};
use crate::errors::AppError;
use crate::format;
use crate::models::{Attachment, AttachmentKind, Illustration, Machine};
use crate::routes::page::{HOME_TITLE, Layout, Nav, render};
use crate::routes::views::{self, MachineCard};
use crate::services::pricing;
use crate::services::wizard::{Access, Answers, Depth, Job, Terrain};
use crate::state::AppState;

/// The machine drawn in the hero (and linked from its caption). The drawing
/// in `partials/hero_drawing.html` is made from this machine's dimensions.
pub const HERO_MACHINE_SLUG: &str = "kubota-kx057-6";
/// Rows in the home page price list (the whole list is in the catalogue).
const PRICE_ROWS: usize = 6;

// ── Home ────────────────────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "public/home.html")]
pub struct HomePage {
    pub layout: Layout,
    pub fleet: FleetSummary,
    pub hero: Option<Machine>,
    /// Answers pre-selected on the site board (a trench in a typical yard).
    pub board: Answers,
    pub jobs: Vec<Job>,
    pub depths: Vec<Depth>,
    pub accesses: Vec<Access>,
    pub ruler: Vec<RulerRow>,
    pub lineup: Vec<LineupItem>,
    pub prices: Vec<MachineCard>,
    pub teaser: Vec<TeaserJob>,
    pub soil: Vec<SoilColumn>,
}

/// One class on the category ruler (a range on a log scale of weight).
pub struct RulerRow {
    pub stats: CategoryStats,
    pub class: Illustration,
    /// Position of the range on the axis, 0–1 (`--from` / `--to` in CSS).
    pub from: f64,
    pub to: f64,
    /// Drawn yellow: the hero machine's class (home) or the chosen class (catalogue).
    pub current: bool,
    /// The catalogue is filtered by this class (`aria-current` on the link).
    pub selected: bool,
}

/// The ruler axis runs from 1 000 to 32 000 кг on a logarithmic scale.
fn ruler_position(weight_kg: i64) -> f64 {
    let x = (weight_kg as f64 / 1000.0).ln() / 32f64.ln();
    x.clamp(0.0, 1.0)
}

/// Category ruler rows from `db::catalog::category_stats`, lightest class first.
/// Classes without active machines are left out. `highlight` is the category
/// drawn yellow; `selected` says whether it is also the catalogue's filter.
pub fn ruler_rows(stats: &[CategoryStats], highlight: Option<i64>, selected: bool) -> Vec<RulerRow> {
    let mut rows: Vec<RulerRow> = stats
        .iter()
        .filter(|s| s.machine_count > 0)
        .filter_map(|s| {
            let current = Some(s.id) == highlight;
            Some(RulerRow {
                class: s.illustration?,
                from: ruler_position(s.min_weight_kg?),
                to: ruler_position(s.max_weight_kg?),
                current,
                selected: current && selected,
                stats: s.clone(),
            })
        })
        .collect();
    rows.sort_by_key(|r| r.stats.min_weight_kg);
    rows
}

/// Same-scale line-up: the 1,80 м person, then every class with the depth of
/// its deepest machine (home page and „За нас“).
pub fn lineup_items(stats: &[CategoryStats]) -> Vec<LineupItem> {
    let mut lineup = vec![LineupItem {
        src: "/static/img/person.svg",
        alt: "Човек с ръст 1,80 м".to_string(),
        width: 60,
        height: 191,
        name: "1,80 м".to_string(),
        caption: "за мащаб".to_string(),
    }];
    for class in Illustration::ALL {
        let Some(depth) = stats.iter().find(|s| s.illustration == Some(class)).and_then(|s| s.max_depth_mm) else {
            continue;
        };
        let (width, height) = class.svg_size();
        lineup.push(LineupItem {
            src: class.svg_path(),
            alt: class.class_label().to_string(),
            width,
            height,
            name: class.class_label().to_string(),
            caption: format!("копае до {}", format::meters(depth)),
        });
    }
    lineup
}

impl RulerRow {
    /// `--from:.492;--to:.628` (three decimals are plenty for a bar).
    pub fn css_vars(&self) -> String {
        format!("--from:{:.3};--to:{:.3}", self.from, self.to)
    }

    /// „5 500–8 800 кг“
    pub fn weight_range(&self) -> String {
        let min = self.stats.min_weight_kg.unwrap_or(0);
        let max = self.stats.max_weight_kg.unwrap_or(min);
        if min == max { format::kg(min) } else { format!("{}–{}", format::number(min), format::kg(max)) }
    }

    /// „3 машини, от“
    pub fn count_text(&self) -> String {
        format::machines(self.stats.machine_count)
    }

    pub fn min_price(&self) -> i64 {
        self.stats.min_price_cents.unwrap_or(0)
    }
}

/// One drawing in the same-scale line-up.
pub struct LineupItem {
    pub src: &'static str,
    pub alt: String,
    /// viewBox width in cm (`--w`), so all drawings keep their true size.
    pub width: u32,
    pub height: u32,
    pub name: String,
    pub caption: String,
}

/// Deepest machine of one class on the soil chart.
pub struct SoilColumn {
    pub short_name: &'static str,
    pub depth_mm: i64,
    /// Does it reach the default depth (1,5 м)?
    pub is_short: bool,
}

impl SoilColumn {
    /// CSS number in metres: `2.8` (`--d`).
    pub fn depth_css(&self) -> String {
        format!("{}", self.depth_mm as f64 / 1000.0)
    }

    /// „2,80“ (the unit is in the axis).
    pub fn depth_label(&self) -> String {
        let cm = (self.depth_mm + 5) / 10;
        format!("{},{:02}", cm / 100, cm % 100)
    }
}

/// One answer of the wizard teaser: a radio tile and the text it shows.
pub struct TeaserJob {
    pub job: Job,
    /// Typical depth in metres, as a CSS number (`data-need`).
    pub need: &'static str,
    pub meta: &'static str,
    pub lead: &'static str,
    pub text: String,
}

/// The job selected when the page opens (a trench, 1,5 м).
const DEFAULT_JOB: Job = Job::Trasheya;
/// The site board starts with a trench up to 1,5 м behind a gate up to 1,6 м.
const BOARD_DEFAULTS: Answers =
    Answers { job: DEFAULT_JOB, depth: Depth::D1, access: Access::W2, terrain: Terrain::Normalen };
const DEFAULT_NEED_MM: i64 = 1_500;

impl HomePage {
    /// „14 машини от 1 120 до 30 000 кг под наем в Пловдив и до 150 км около него.“
    pub fn hero_lede(&self) -> String {
        let count = format::machines(self.fleet.machine_count);
        let min = format::number(self.fleet.min_weight_kg.unwrap_or(0));
        let max = format::kg(self.fleet.max_weight_kg.unwrap_or(0));
        format!(
            "{count} от {min} до {max} под наем в Пловдив и до {} км около него. \
             За всяка виждате размерите, свободните дни и крайната цена, преди да се обадите.",
            pricing::MAX_KM
        )
    }

    pub fn max_km(&self) -> i64 {
        pricing::MAX_KM
    }

    /// „10 % отстъпка“ (the first discount tier).
    pub fn first_discount(&self) -> String {
        format!("{} отстъпка", format::percent(pricing::discount_percent(7)))
    }

    /// „От 7 дни отстъпката е 10 %, от 14 дни 15 %, от 30 дни 20 %. …“
    pub fn discounts_text(&self) -> String {
        let p = |days| format::percent(pricing::discount_percent(days));
        format!(
            "От 7 дни отстъпката е {}, от 14 дни {}, от 30 дни {}. Съботите и неделите се плащат наполовина.",
            p(7),
            p(14),
            p(30)
        )
    }

    /// „Транспорт: 2 курса по 45,00 € + 1,60 € на км за машини до 12 000 кг.“
    pub fn transport_text(&self) -> String {
        format!(
            "Транспорт: 2 курса по {} + {} на км за машини до {}.",
            format::money(pricing::LIGHT_TRIP_FIXED),
            format::money(pricing::LIGHT_PER_KM),
            format::kg(pricing::HEAVY_WEIGHT_KG)
        )
    }

    /// „Целият каталог, 14 машини“
    pub fn catalog_link_text(&self) -> String {
        format!("Целият каталог, {}", format::machines(self.fleet.machine_count))
    }

    pub fn default_job(&self) -> Job {
        DEFAULT_JOB
    }

    pub fn default_answer(&self) -> Option<&TeaserJob> {
        self.teaser.iter().find(|t| t.job == DEFAULT_JOB)
    }

    /// „нужни 1,5 м“
    pub fn default_need_label(&self) -> String {
        format!("нужни {}", format::meters_short(DEFAULT_NEED_MM))
    }

    /// Accessible description of the soil chart.
    pub fn soil_label(&self) -> String {
        let reach: Vec<String> = self
            .soil
            .iter()
            .map(|c| format!("{} до {}", c.short_name.to_lowercase(), format::meters(c.depth_mm)))
            .collect();
        format!("Разрез на почвата: {}. Най-дълбоко копаещата машина от всеки клас: {}.", self.default_need_label(), reach.join(", "))
    }

    /// Hero caption: „мидибагер 5 500 кг“.
    pub fn hero_class_and_weight(&self) -> String {
        match &self.hero {
            Some(m) => format!("{} {}", m.illustration.class_label().to_lowercase(), format::kg(m.weight_kg)),
            None => String::new(),
        }
    }
}

/// Short class names on the soil chart columns.
fn short_class(class: Illustration) -> &'static str {
    match class {
        Illustration::Mini => "Мини",
        Illustration::Midi => "Миди",
        Illustration::Backhoe => "Товарач",
        Illustration::Wheeled => "Колесен",
        Illustration::Crawler => "Верижен",
    }
}

/// The five teaser answers. Prices in the texts come from the database.
fn teaser_jobs(stats: &[CategoryStats], attachments: &[crate::models::Attachment]) -> Vec<TeaserJob> {
    let class_stat = |class| stats.iter().find(|s| s.illustration == Some(class));
    let from_price = |class| {
        class_stat(class)
            .and_then(|s| s.min_price_cents)
            .map(|c| format!(", от {} на ден", format::money_whole(c)))
            .unwrap_or_default()
    };
    let attachment_price = |pick: &dyn Fn(&crate::models::Attachment) -> bool| {
        attachments.iter().filter(|a| a.active && pick(a)).map(|a| a.price_per_day_cents).min()
    };
    let grading = attachment_price(&|a| a.slug.contains("planirovachna"))
        .map(|c| format!(" Планировъчната кофа е {} на ден.", format::money_whole(c)))
        .unwrap_or_default();
    let hammer = attachment_price(&|a| a.kind == AttachmentKind::Hammer)
        .map(|c| format!(" ({} на ден)", format::money_whole(c)))
        .unwrap_or_default();
    let midi_weight = class_stat(Illustration::Midi)
        .and_then(|s| s.min_weight_kg)
        .map(|kg| format!(" от {}", format::kg(kg)))
        .unwrap_or_default();

    vec![
        TeaserJob {
            job: Job::Osnovi,
            need: "2",
            meta: "обикновено до 2 м",
            lead: "Основи или басейн:",
            text: format!(
                "обикновено до 2\u{a0}м. Мини багерът стига, но товари бавно. Мидибагер{midi_weight} копае с резерв \
                 и изнася пръстта по-бързо{}.",
                from_price(Illustration::Midi)
            ),
        },
        TeaserJob {
            job: Job::Trasheya,
            need: "1.5",
            meta: "до 1,5 м",
            lead: "Канал за ВиК или кабел:",
            text: format!(
                "обикновено до 1,5\u{a0}м дълбочина и 40–60\u{a0}см ширина. Стигат всички класове. \
                 Най-изгоден е мини багер с тясна кофа 30\u{a0}см{}.",
                from_price(Illustration::Mini)
            ),
        },
        TeaserJob {
            job: Job::Gradina,
            need: "0.6",
            meta: "до 0,6 м, често през тесен вход",
            lead: "Градина и подравняване:",
            text: format!(
                "плитко, до 0,6\u{a0}м, но често през тесен вход. Мини багер под 1\u{a0}м ширина минава през врата.{grading}"
            ),
        },
        TeaserJob {
            job: Job::Razbivane,
            need: "0.5",
            meta: "трябва хидравличен чук",
            lead: "Разбиване на бетон:",
            text: format!(
                "тук важи масата, не дълбочината. За плочи до 15\u{a0}см стига мини багер с малък чук{hammer}. \
                 За фундаменти вземете мидибагер с голям чук."
            ),
        },
        TeaserJob {
            job: Job::Izkop,
            need: "3.5",
            meta: "мазе, 3 м и повече",
            lead: "Голям изкоп:",
            text: "за мазе се копае около 3,5\u{a0}м. Мини багерите не стигат. Вземете мидибагер или верижен багер, \
                   който пълни камион с 3–4 кофи."
                .to_string(),
        },
    ]
}

/// `GET /` – the home page.
pub async fn home(State(state): State<AppState>, layout: Layout) -> Result<Response, AppError> {
    let db = &state.db;
    let today = layout.today;
    let fleet = db::catalog::fleet_summary(db).await?;
    let hero = db::catalog::machine_by_slug(db, HERO_MACHINE_SLUG).await?;
    let mut stats = db::catalog::category_stats(db).await?;
    stats.retain(|s| s.machine_count > 0);
    stats.sort_by_key(|s| s.min_weight_kg);
    let attachments = db::catalog::list_attachments(db).await?;

    // Category ruler (the hero machine's class is yellow) and same-scale line-up.
    let ruler = ruler_rows(&stats, hero.as_ref().map(|m| m.category_id), false);
    let lineup = lineup_items(&stats);

    // Soil chart: the deepest machine of each class.
    let mut soil = Vec::new();
    for class in Illustration::ALL {
        let Some(depth) = stats.iter().find(|s| s.illustration == Some(class)).and_then(|s| s.max_depth_mm) else {
            continue;
        };
        soil.push(SoilColumn { short_name: short_class(class), depth_mm: depth, is_short: depth < DEFAULT_NEED_MM });
    }
    soil.sort_by_key(|c| c.depth_mm);

    // Price list: the most rented machines of the last year, lightest first.
    let machines = db::catalog::list_machines(db, &CatalogFilter::default()).await?;
    let top = db::stats::top_machines(db, today, 365, PRICE_ROWS as i64).await?;
    let mut picked: Vec<Machine> = top.iter().filter_map(|t| machines.iter().find(|m| m.id == t.machine_id).cloned()).collect();
    for m in &machines {
        if picked.len() >= PRICE_ROWS {
            break;
        }
        if !picked.iter().any(|p| p.id == m.id) {
            picked.push(m.clone());
        }
    }
    picked.sort_by_key(|m| (m.weight_kg, m.id));
    let prices = views::with_availability(db, today, picked).await?;

    let mut layout = layout;
    layout.title = HOME_TITLE.to_string();
    let page = HomePage {
        layout,
        fleet,
        hero,
        board: BOARD_DEFAULTS,
        jobs: Job::ALL.to_vec(),
        depths: Depth::ALL.to_vec(),
        accesses: Access::ALL.to_vec(),
        ruler,
        lineup,
        prices,
        teaser: teaser_jobs(&stats, &attachments),
        soil,
    };
    render(&page)
}

// ── Prices and conditions ───────────────────────────────────────────────────
//
// Every number on /ceni is computed by `services::pricing` (the same function
// that prices a real request), so the page can never disagree with the slip.

#[derive(Template)]
#[template(path = "public/prices.html")]
pub struct PricesPage {
    pub layout: Layout,
    /// Every active machine, lightest first.
    pub rows: Vec<PriceRow>,
    pub attachments: Vec<Attachment>,
    pub tiers: Vec<DiscountTier>,
    pub transport: Vec<TransportRow>,
    /// The worked example (Kubota KX057-6, 7 days, operator, hammer, 20 km).
    pub example: Option<PriceExample>,
    /// The same machine without extras, for several rental lengths.
    pub durations: Vec<DurationRow>,
    /// Lowest and highest operator price per day in the fleet.
    pub operator_range: (i64, i64),
}

/// One machine in the price list.
pub struct PriceRow {
    pub machine: Machine,
}

impl PriceRow {
    /// Price per day after the long-rental discount for `days` days.
    pub fn per_day_for(&self, days: i64) -> i64 {
        let price = self.machine.price_per_day_cents;
        price - pricing::percent_of(price, pricing::discount_percent(days))
    }
}

/// „7–13 дни → 10 %“
pub struct DiscountTier {
    pub label: String,
    pub percent: i64,
}

/// Transport for one distance, light and heavy machines (both trips).
pub struct TransportRow {
    pub km: i64,
    pub light_cents: i64,
    pub heavy_cents: i64,
}

/// The worked example shown as the price slip.
pub struct PriceExample {
    pub machine: Machine,
    pub attachment: Option<Attachment>,
    pub km: i64,
    pub slip: views::PriceSlip,
}

impl PriceExample {
    /// „Kubota KX057-6 от петък, 9 октомври, до четвъртък, 15 октомври, с оператор, …“
    pub fn description(&self) -> String {
        let mut text = format!(
            "{} от {}, {}, до {}, {}, с оператор",
            self.machine.name,
            format::weekday_name(self.slip.start),
            format::day_month(self.slip.start),
            format::weekday_name(self.slip.end),
            format::day_month(self.slip.end),
        );
        if let Some(a) = &self.attachment {
            text.push_str(&format!(", приставка „{}“", a.name));
        }
        text.push_str(&format!(" и доставка на {} км от склада.", self.km));
        text
    }
}

/// One rental length in the „колко струва“ table.
pub struct DurationRow {
    pub label: &'static str,
    pub b: pricing::PriceBreakdown,
}

impl DurationRow {
    /// „5 + 2“ (weekdays + Saturdays and Sundays).
    pub fn day_split(&self) -> String {
        format!("{} + {}", self.b.weekdays, self.b.weekend_days)
    }

    /// Average price per day, net: what the rental really costs per day.
    pub fn per_day_cents(&self) -> i64 {
        (self.b.net_cents + self.b.days / 2) / self.b.days
    }

    /// „10 %“ or „няма“
    pub fn discount_text(&self) -> String {
        if self.b.discount_percent == 0 { "няма".to_string() } else { format::percent(self.b.discount_percent) }
    }
}

impl PricesPage {
    pub fn weekend_percent(&self) -> String {
        format::percent(pricing::WEEKEND_PERCENT)
    }

    pub fn vat_percent(&self) -> String {
        format::percent(pricing::VAT_PERCENT)
    }

    pub fn max_days(&self) -> i64 {
        pricing::MAX_DAYS
    }

    pub fn max_km(&self) -> i64 {
        pricing::MAX_KM
    }

    /// „12 000 кг“
    pub fn heavy_limit(&self) -> String {
        format::kg(pricing::HEAVY_WEIGHT_KG)
    }

    /// „45,00 € + 1,60 € на км“
    pub fn light_trip(&self) -> String {
        format!("{} + {} на км", format::money(pricing::LIGHT_TRIP_FIXED), format::money(pricing::LIGHT_PER_KM))
    }

    /// „90,00 € + 2,40 € на км“
    pub fn heavy_trip(&self) -> String {
        format!("{} + {} на км", format::money(pricing::HEAVY_TRIP_FIXED), format::money(pricing::HEAVY_PER_KM))
    }

    /// „от 140,00 до 200,00 € на ден“
    pub fn operator_text(&self) -> String {
        let (min, max) = self.operator_range;
        if min == max {
            format!("{} на ден", format::money(min))
        } else {
            format!("от {} до {} на ден", format::amount(min), format::money(max))
        }
    }
}

/// The first `weekday` strictly after `today` (examples always lie in the future).
fn next_weekday(today: NaiveDate, weekday: Weekday) -> NaiveDate {
    let mut day = today + Duration::days(1);
    while day.weekday() != weekday {
        day += Duration::days(1);
    }
    day
}

/// A machine without extras, collected from our yard.
fn plain_input(machine: &Machine, start: NaiveDate, days: i64) -> pricing::PriceInput {
    pricing::PriceInput {
        start,
        end: start + Duration::days(days - 1),
        machine_day_cents: machine.price_per_day_cents,
        operator_day_cents: machine.operator_price_per_day_cents,
        with_operator: false,
        attachment_day_cents: vec![],
        delivery_km: 0,
        heavy_transport: machine.is_heavy(),
    }
}

/// Transport for `km` from `pricing::quote` (one day, nothing else priced).
fn transport_cents(day: NaiveDate, km: i64, heavy: bool) -> Result<i64, AppError> {
    let input = pricing::PriceInput {
        start: day,
        end: day,
        machine_day_cents: 0,
        operator_day_cents: 0,
        with_operator: false,
        attachment_day_cents: vec![],
        delivery_km: km,
        heavy_transport: heavy,
    };
    let b = pricing::quote(&input).map_err(|e| AppError::Internal(e.to_string()))?;
    Ok(b.transport_cents)
}

/// `GET /ceni` – the pricing rules of architecture §4 in plain Bulgarian.
pub async fn prices(State(state): State<AppState>, layout: Layout) -> Result<Response, AppError> {
    let db = &state.db;
    let today = layout.today;
    let mut machines = db::catalog::list_machines(db, &CatalogFilter::default()).await?;
    machines.sort_by_key(|m| (m.weight_kg, m.id));
    let attachments: Vec<Attachment> = db::catalog::list_attachments(db).await?.into_iter().filter(|a| a.active).collect();

    // Discount tiers: the boundaries are the days where `discount_percent` changes.
    let tiers = [(1, 6), (7, 13), (14, 29), (30, pricing::MAX_DAYS)]
        .into_iter()
        .map(|(from, to)| DiscountTier { label: format!("{from}–{to} дни"), percent: pricing::discount_percent(from) })
        .collect();

    let transport = [10, 20, 50, 100, pricing::MAX_KM]
        .into_iter()
        .map(|km| {
            Ok(TransportRow { km, light_cents: transport_cents(today, km, false)?, heavy_cents: transport_cents(today, km, true)? })
        })
        .collect::<Result<Vec<_>, AppError>>()?;

    // The worked example uses the hero machine (any machine if it is missing).
    let featured = machines.iter().find(|m| m.slug == HERO_MACHINE_SLUG).or(machines.first()).cloned();
    let mut example = None;
    let mut durations = Vec::new();
    if let Some(machine) = featured {
        // Friday to Thursday: 7 days, of them 2 at half price, first discount tier.
        let start = next_weekday(today, Weekday::Fri);
        let hammer = db::catalog::attachments_for_machine(db, machine.id)
            .await?
            .into_iter()
            .filter(|a| a.active && a.kind == AttachmentKind::Hammer)
            .min_by_key(|a| a.price_per_day_cents);
        let km = 20;
        let input = pricing::PriceInput {
            with_operator: true,
            attachment_day_cents: hammer.iter().map(|a| a.price_per_day_cents).collect(),
            delivery_km: km,
            ..plain_input(&machine, start, 7)
        };
        let b = pricing::quote(&input).map_err(|e| AppError::Internal(e.to_string()))?;

        // Rental lengths starting on a Monday.
        let monday = next_weekday(today, Weekday::Mon);
        let saturday = monday + Duration::days(5);
        let lengths: [(&'static str, NaiveDate, i64); 6] = [
            ("1 делничен ден", monday, 1),
            ("Събота и неделя", saturday, 2),
            ("От понеделник до петък", monday, 5),
            ("7 дни", monday, 7),
            ("14 дни", monday, 14),
            ("30 дни", monday, 30),
        ];
        for (label, start, days) in lengths {
            let b = pricing::quote(&plain_input(&machine, start, days)).map_err(|e| AppError::Internal(e.to_string()))?;
            durations.push(DurationRow { label, b });
        }

        example = Some(PriceExample { slip: views::PriceSlip::new(input.start, input.end, b), machine, attachment: hammer, km });
    }

    let operator_range = (
        machines.iter().map(|m| m.operator_price_per_day_cents).min().unwrap_or(0),
        machines.iter().map(|m| m.operator_price_per_day_cents).max().unwrap_or(0),
    );
    let page = PricesPage {
        layout: layout.titled("Цени и условия", Nav::Prices).described(
            "Как се смята цената за наем на багер: цена на ден, събота и неделя на половин цена, \
             отстъпки от 7 дни, оператор, транспорт по километри и ДДС. С пример и цени за всяка машина.",
        ),
        rows: machines.into_iter().map(|machine| PriceRow { machine }).collect(),
        attachments,
        tiers,
        transport,
        example,
        durations,
        operator_range,
    };
    render(&page)
}

// ── About ───────────────────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "public/about.html")]
pub struct AboutPage {
    pub layout: Layout,
    pub fleet: FleetSummary,
    pub class_count: i64,
    pub lineup: Vec<LineupItem>,
    /// Deepest digging machine in the fleet, in mm.
    pub deepest_mm: i64,
    /// Narrowest machine, in mm (passes through a garden gate).
    pub narrowest_mm: i64,
    /// Average age of the fleet in whole years.
    pub average_age: i64,
    /// Rental days of the whole fleet over the last 12 months.
    pub rented_days: i64,
    pub operator_min_cents: i64,
}

impl AboutPage {
    /// „14 машини“
    pub fn machine_count(&self) -> String {
        format::machines(self.fleet.machine_count)
    }

    /// „1 120–30 000 кг“
    pub fn weight_range(&self) -> String {
        let min = self.fleet.min_weight_kg.unwrap_or(0);
        let max = self.fleet.max_weight_kg.unwrap_or(0);
        format!("{}–{}", format::number(min), format::kg(max))
    }

    /// For sentences: „от 1 120 до 30 000 кг“
    pub fn weight_from_to(&self) -> String {
        let min = self.fleet.min_weight_kg.unwrap_or(0);
        let max = self.fleet.max_weight_kg.unwrap_or(0);
        format!("от {} до {}", format::number(min), format::kg(max))
    }

    /// „4 години“ / „1 година“
    pub fn age_text(&self) -> String {
        format!("{} {}", self.average_age, format::plural(self.average_age, "година", "години"))
    }

    pub fn max_km(&self) -> i64 {
        pricing::MAX_KM
    }
}

/// `GET /za-nas`
pub async fn about(State(state): State<AppState>, layout: Layout) -> Result<Response, AppError> {
    let db = &state.db;
    let today = layout.today;
    let fleet = db::catalog::fleet_summary(db).await?;
    let stats = db::catalog::category_stats(db).await?;
    let machines = db::catalog::list_machines(db, &CatalogFilter::default()).await?;
    let rented_days = db::stats::top_machines(db, today, 365, 1_000).await?.iter().map(|u| u.booked_days).sum();

    let count = machines.len().max(1) as i64;
    let total_age: i64 = machines.iter().map(|m| (i64::from(today.year()) - m.year_made).max(0)).sum();
    let page = AboutPage {
        layout: layout.titled("За нас", Nav::About).described(
            "Багериста е малка фирма от Пловдив, която отдава под наем багери от 1 до 30 тона, \
             с доставка до 150 км. Как работим и защо показваме всяка машина в мащаб.",
        ),
        class_count: stats.iter().filter(|s| s.machine_count > 0).count() as i64,
        lineup: lineup_items(&stats),
        deepest_mm: machines.iter().map(|m| m.dig_depth_mm).max().unwrap_or(0),
        narrowest_mm: machines.iter().map(|m| m.width_mm).min().unwrap_or(0),
        average_age: (total_age + count / 2) / count,
        rented_days,
        operator_min_cents: machines.iter().map(|m| m.operator_price_per_day_cents).min().unwrap_or(0),
        fleet,
    };
    render(&page)
}

// ── Contacts ────────────────────────────────────────────────────────────────

#[derive(Template)]
#[template(path = "public/contacts.html")]
pub struct ContactsPage {
    pub layout: Layout,
    pub hours: Vec<HoursRow>,
}

impl ContactsPage {
    pub fn max_km(&self) -> i64 {
        pricing::MAX_KM
    }
}

/// One day of the week in the working-hours table.
pub struct HoursRow {
    pub day: &'static str,
    /// „7:30–18:00“, or `None` on a day off.
    pub hours: Option<&'static str>,
    pub is_today: bool,
}

/// Working hours, Monday first (the same as in the utility bar and footer).
const HOURS: [(Weekday, &str, Option<&str>); 7] = [
    (Weekday::Mon, "Понеделник", Some("7:30–18:00")),
    (Weekday::Tue, "Вторник", Some("7:30–18:00")),
    (Weekday::Wed, "Сряда", Some("7:30–18:00")),
    (Weekday::Thu, "Четвъртък", Some("7:30–18:00")),
    (Weekday::Fri, "Петък", Some("7:30–18:00")),
    (Weekday::Sat, "Събота", Some("8:00–13:00")),
    (Weekday::Sun, "Неделя", None),
];

/// `GET /kontakti`
pub async fn contacts(layout: Layout) -> Result<Response, AppError> {
    let today = layout.today.weekday();
    let hours = HOURS
        .into_iter()
        .map(|(weekday, day, hours)| HoursRow { day, hours, is_today: weekday == today })
        .collect();
    let page = ContactsPage {
        layout: layout.titled("Контакти", Nav::Contacts).described(
            "Багериста ЕООД, Пловдив, бул. „Кукленско шосе“ 17. Телефон 032 64 12 80, \
             naem@bagerista.bg. Работно време: пн–пт 7:30–18:00, сб 8:00–13:00.",
        ),
        hours,
    };
    render(&page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruler_uses_a_log_scale() {
        assert_eq!(format!("{:.3}", ruler_position(5_500)), "0.492");
        assert_eq!(format!("{:.3}", ruler_position(8_800)), "0.628");
        assert_eq!(ruler_position(500), 0.0);
        assert_eq!(ruler_position(40_000), 1.0);
    }

    #[test]
    fn soil_labels() {
        let c = SoilColumn { short_name: "Мини", depth_mm: 2_800, is_short: false };
        assert_eq!(c.depth_css(), "2.8");
        assert_eq!(c.depth_label(), "2,80");
    }
}
