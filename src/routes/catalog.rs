//! The catalogue with filters (`/katalog`), full page or htmx fragment.
//!
//! Filtering happens on the server (`db::catalog::list_machines`). The filter
//! form is a plain GET form, so it works without JavaScript. With htmx, every
//! change sends the same GET with the header `HX-Request: true`; the handler
//! then answers with only the results (`public/catalog_fragment.html`) and
//! tells htmx which address to show in the browser (`HX-Push-Url`), so the URL
//! always matches the filters and can be bookmarked or shared.

use askama::Template;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::Response;

use crate::auth::encode_query_value;
use crate::db;
use crate::db::catalog::{CatalogFilter, CatalogSort, CategoryStats};
use crate::errors::AppError;
use crate::format;
use crate::routes::page::{Layout, Nav, Params, is_htmx, render};
use crate::routes::public::{RulerRow, ruler_rows};
use crate::routes::views::{self, MachineCard, Pagination};
use crate::state::AppState;

/// Cards per page (4 rows of 3 on a wide screen).
pub const PER_PAGE: i64 = 12;
/// Choices of „Копае поне до“, in mm.
const DEPTH_CHOICES: [i64; 5] = [1_500, 2_500, 4_000, 5_000, 6_000];
const SORTS: [CatalogSort; 3] = [CatalogSort::Price, CatalogSort::Weight, CatalogSort::Depth];

// ── Filters from the query string ───────────────────────────────────────────

/// `/katalog?kategoria=&max_teglo=&min_dalbochina=&max_cena=&sort=&strana=`,
/// already checked. A missing, empty or invalid value means „без значение“
/// (a typo in the address shows the whole catalogue, never an error page).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CatalogQuery {
    /// Slug of an existing category.
    pub kategoria: Option<String>,
    /// Maximum operating weight, кг.
    pub max_teglo: Option<i64>,
    /// Minimum digging depth, мм.
    pub min_dalbochina: Option<i64>,
    /// Maximum price per day in whole euros (as the visitor types it).
    pub max_cena: Option<i64>,
    pub sort: CatalogSort,
    pub strana: i64,
}

/// A positive whole number; spaces are allowed („6 000“).
fn positive_number(value: Option<&str>) -> Option<i64> {
    let digits: String = value?.chars().filter(|c| !c.is_whitespace()).collect();
    digits.parse::<i64>().ok().filter(|n| *n > 0)
}

impl CatalogQuery {
    /// Reads the query string. Unknown category slugs are ignored.
    pub fn from_params(params: &Params, known_slugs: &[&str]) -> CatalogQuery {
        CatalogQuery {
            kategoria: params.get("kategoria").filter(|s| known_slugs.contains(s)).map(str::to_string),
            max_teglo: positive_number(params.get("max_teglo")),
            min_dalbochina: positive_number(params.get("min_dalbochina")),
            max_cena: positive_number(params.get("max_cena")),
            sort: CatalogSort::parse(params.get("sort").unwrap_or("")),
            strana: positive_number(params.get("strana")).unwrap_or(1),
        }
    }

    /// The same filters for the SQL query (euros → cents).
    pub fn to_filter(&self) -> CatalogFilter {
        CatalogFilter {
            category_slug: self.kategoria.clone(),
            max_weight_kg: self.max_teglo,
            min_depth_mm: self.min_dalbochina,
            max_price_cents: self.max_cena.map(|euros| euros.saturating_mul(100)),
            sort: self.sort,
            include_inactive: false,
        }
    }

    /// Is anything narrowing the list? (Sorting does not count.)
    pub fn is_filtered(&self) -> bool {
        self.kategoria.is_some() || self.max_teglo.is_some() || self.min_dalbochina.is_some() || self.max_cena.is_some()
    }

    /// The tidy address of these filters, without empty fields and without
    /// the page: `/katalog?kategoria=midibageri&sort=teglo`.
    pub fn href(&self) -> String {
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if let Some(slug) = &self.kategoria {
            pairs.push(("kategoria", encode_query_value(slug)));
        }
        if let Some(kg) = self.max_teglo {
            pairs.push(("max_teglo", kg.to_string()));
        }
        if let Some(mm) = self.min_dalbochina {
            pairs.push(("min_dalbochina", mm.to_string()));
        }
        if let Some(euros) = self.max_cena {
            pairs.push(("max_cena", euros.to_string()));
        }
        if self.sort != CatalogSort::default() {
            pairs.push(("sort", self.sort.param().to_string()));
        }
        if pairs.is_empty() {
            return "/katalog".to_string();
        }
        let query: Vec<String> = pairs.into_iter().map(|(k, v)| format!("{k}={v}")).collect();
        format!("/katalog?{}", query.join("&"))
    }
}

// ── View structs ────────────────────────────────────────────────────────────

/// One radio of the „Клас“ filter.
pub struct ClassOption {
    /// Empty for „Всички“.
    pub slug: String,
    pub name: String,
    pub count: i64,
    pub checked: bool,
}

/// One `<option>` of a select.
pub struct SelectOption {
    pub value: String,
    pub label: String,
    pub selected: bool,
}

/// What the htmx fragment replaces: cards, pages, the count and the ruler.
pub struct CatalogResults {
    pub cards: Vec<MachineCard>,
    pub pager: Pagination,
    pub total: i64,
    pub filtered: bool,
    /// Name and description of the chosen class (shown above the cards).
    pub category: Option<CategoryStats>,
}

impl CatalogResults {
    /// „Намерихме 14 машини, показваме 1–12.“ (role="status" reads it out after a change.)
    pub fn found_text(&self) -> String {
        if self.total == 0 {
            return "Не намерихме машини.".to_string();
        }
        let verb = format!("Намерихме {}", format::machines(self.total));
        if !self.pager.is_needed() {
            return format!("{verb}.");
        }
        let first = self.pager.offset(PER_PAGE) + 1;
        let last = (first + PER_PAGE - 1).min(self.total);
        format!("{verb}, показваме {first}–{last}.")
    }
}

#[derive(Template)]
#[template(path = "public/catalog.html")]
pub struct CatalogPage {
    pub layout: Layout,
    pub query: CatalogQuery,
    pub ruler: Vec<RulerRow>,
    pub classes: Vec<ClassOption>,
    pub depths: Vec<SelectOption>,
    pub sorts: Vec<SelectOption>,
    pub results: CatalogResults,
    /// Machines in the whole catalogue (the lede and „Всички“).
    pub fleet_count: i64,
}

impl CatalogPage {
    /// The value of a number field: „6000“ or empty.
    pub fn number_value(value: &Option<i64>) -> String {
        value.map(|n| n.to_string()).unwrap_or_default()
    }

    /// „14 машини в 5 класа, от 1 120 до 30 000 кг.“
    pub fn lede(&self) -> String {
        let classes = self.ruler.len();
        let min = self.ruler.iter().filter_map(|r| r.stats.min_weight_kg).min().unwrap_or(0);
        let max = self.ruler.iter().filter_map(|r| r.stats.max_weight_kg).max().unwrap_or(0);
        format!(
            "{} в {classes} {}, от {} до {}. Цените са на ден, без ДДС. Съботите и неделите се плащат наполовина, \
             а от 7 дни има отстъпка.",
            format::machines(self.fleet_count),
            format::plural(classes as i64, "клас", "класа"),
            format::number(min),
            format::kg(max)
        )
    }
}

/// Only the parts htmx swaps (see `templates/public/catalog_fragment.html`).
#[derive(Template)]
#[template(path = "public/catalog_fragment.html")]
pub struct CatalogFragment {
    pub ruler: Vec<RulerRow>,
    pub results: CatalogResults,
}

/// Depth choices; a value from the address that is not in the list is added,
/// so the select always shows what is really filtered.
fn depth_options(current: Option<i64>) -> Vec<SelectOption> {
    let mut values = DEPTH_CHOICES.to_vec();
    if let Some(mm) = current.filter(|mm| !values.contains(mm)) {
        values.push(mm);
        values.sort();
    }
    let mut options = vec![SelectOption { value: String::new(), label: "без значение".to_string(), selected: current.is_none() }];
    options.extend(values.into_iter().map(|mm| SelectOption {
        value: mm.to_string(),
        label: format::meters_short(mm),
        selected: Some(mm) == current,
    }));
    options
}

fn sort_options(current: CatalogSort) -> Vec<SelectOption> {
    SORTS
        .into_iter()
        .map(|s| SelectOption { value: s.param().to_string(), label: s.label().to_string(), selected: s == current })
        .collect()
}

// ── Handler ─────────────────────────────────────────────────────────────────

/// `GET /katalog` – `public/catalog.html`; with `HX-Request` only the
/// fragment (cards, pages, count, ruler).
pub async fn index(
    State(state): State<AppState>,
    layout: Layout,
    headers: HeaderMap,
    Query(params): Query<Params>,
) -> Result<Response, AppError> {
    let db = &state.db;
    let stats = db::catalog::category_stats(db).await?;
    let slugs: Vec<&str> = stats.iter().map(|s| s.slug.as_str()).collect();
    let query = CatalogQuery::from_params(&params, &slugs);

    // The fleet is small (14 machines), so we load every match and cut the
    // page out in Rust instead of a second COUNT query.
    let machines = db::catalog::list_machines(db, &query.to_filter()).await?;
    let total = machines.len() as i64;
    let pager = Pagination::new(query.strana, total, PER_PAGE, &query.href());
    let page_machines = machines.into_iter().skip(pager.offset(PER_PAGE) as usize).take(PER_PAGE as usize).collect();
    let cards = views::with_availability(db, layout.today, page_machines).await?;

    let category = query.kategoria.as_ref().and_then(|slug| stats.iter().find(|s| &s.slug == slug)).cloned();
    let ruler = ruler_rows(&stats, category.as_ref().map(|c| c.id), true);
    let results = CatalogResults { cards, pager, total, filtered: query.is_filtered(), category };

    // htmx asks for the fragment. A history restore (back button after the
    // cache was emptied) needs the whole page again.
    let restoring = headers.contains_key("hx-history-restore-request");
    let mut response = if is_htmx(&headers) && !restoring {
        let mut response = render(&CatalogFragment { ruler, results })?;
        if let Ok(url) = HeaderValue::from_str(&tidy_url(&query)) {
            response.headers_mut().insert("hx-push-url", url);
        }
        response
    } else {
        let fleet_count = stats.iter().map(|s| s.machine_count).sum();
        let mut classes = vec![ClassOption {
            slug: String::new(),
            name: "Всички".to_string(),
            count: fleet_count,
            checked: query.kategoria.is_none(),
        }];
        let mut by_weight: Vec<&CategoryStats> = stats.iter().collect();
        by_weight.sort_by_key(|s| (s.min_weight_kg.is_none(), s.min_weight_kg));
        classes.extend(by_weight.into_iter().map(|s| ClassOption {
            slug: s.slug.clone(),
            name: s.name.clone(),
            count: s.machine_count,
            checked: query.kategoria.as_deref() == Some(s.slug.as_str()),
        }));
        let page = CatalogPage {
            layout: layout.titled("Каталог", Nav::Catalog),
            depths: depth_options(query.min_dalbochina),
            sorts: sort_options(query.sort),
            query,
            ruler,
            classes,
            results,
            fleet_count,
        };
        render(&page)?
    };
    // The same address answers with a page or a fragment: tell caches apart.
    response.headers_mut().insert(header::VARY, HeaderValue::from_static("HX-Request"));
    Ok(response)
}

/// The address htmx puts in the browser bar: the tidy filters plus the page.
fn tidy_url(query: &CatalogQuery) -> String {
    let href = query.href();
    if query.strana <= 1 {
        return href;
    }
    let sep = if href.contains('?') { '&' } else { '?' };
    format!("{href}{sep}strana={}", query.strana)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(pairs: &[(&str, &str)]) -> Params {
        Params(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
    }

    const SLUGS: [&str; 2] = ["mini-bageri", "midibageri"];

    #[test]
    fn empty_and_invalid_values_mean_no_filter() {
        let q = CatalogQuery::from_params(
            &params(&[("kategoria", "nyama-takava"), ("max_teglo", ""), ("min_dalbochina", "abc"), ("max_cena", "-5")]),
            &SLUGS,
        );
        assert_eq!(q, CatalogQuery { strana: 1, ..CatalogQuery::default() });
        assert!(!q.is_filtered());
        assert_eq!(q.href(), "/katalog");
    }

    #[test]
    fn filters_are_parsed_and_written_back_tidy() {
        let q = CatalogQuery::from_params(
            &params(&[
                ("kategoria", "midibageri"),
                ("max_teglo", "6 000"),
                ("min_dalbochina", "2500"),
                ("max_cena", "200"),
                ("sort", "teglo"),
                ("strana", "2"),
            ]),
            &SLUGS,
        );
        assert_eq!(q.max_teglo, Some(6_000));
        assert_eq!(q.to_filter().max_price_cents, Some(20_000));
        assert_eq!(q.to_filter().category_slug.as_deref(), Some("midibageri"));
        assert!(q.is_filtered());
        assert_eq!(q.href(), "/katalog?kategoria=midibageri&max_teglo=6000&min_dalbochina=2500&max_cena=200&sort=teglo");
        assert_eq!(tidy_url(&q), format!("{}&strana=2", q.href()));
    }

    #[test]
    fn depth_select_keeps_an_unusual_value() {
        let options = depth_options(Some(3_000));
        let labels: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["без значение", "1,5\u{a0}м", "2,5\u{a0}м", "3\u{a0}м", "4\u{a0}м", "5\u{a0}м", "6\u{a0}м"]);
        assert!(options[3].selected);
        assert!(depth_options(None)[0].selected);
    }

    #[test]
    fn found_text_names_the_shown_range() {
        let results = |total, page| CatalogResults {
            cards: Vec::new(),
            pager: Pagination::new(page, total, PER_PAGE, "/katalog"),
            total,
            filtered: false,
            category: None,
        };
        assert_eq!(results(0, 1).found_text(), "Не намерихме машини.");
        assert_eq!(results(1, 1).found_text(), "Намерихме 1 машина.");
        assert_eq!(results(14, 1).found_text(), "Намерихме 14 машини, показваме 1–12.");
        assert_eq!(results(14, 2).found_text(), "Намерихме 14 машини, показваме 13–14.");
    }
}
