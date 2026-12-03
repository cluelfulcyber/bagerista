//! Public pages of the „public“ track: catalogue with filters (full page and
//! htmx fragment), „Цени и условия“, „За нас“, „Контакти“.
// Money in cents is written as euros_cents (160_00) in the shared helpers.
#![allow(clippy::inconsistent_digit_grouping)]

mod common;

use axum::http::{StatusCode, header};
use common::{get, get_htmx, seeded_app, test_app};

#[tokio::test]
async fn catalogue_filters_by_class() {
    let (app, _pool, _fx) = test_app().await;
    let r = get(&app, "/katalog?kategoria=mini-bageri", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("<html"));
    assert!(r.body.contains("Kubota KX019-4"));
    assert!(!r.body.contains("Kubota KX057-6</a></h3>"), "midi machine must not be listed as a card");
    assert!(r.body.contains("Намерихме 1 машина."));
    // the chosen class is marked in the ruler and in the radio list
    assert!(r.body.contains("href=\"/katalog?kategoria=mini-bageri\" aria-current=\"true\""));
    assert!(r.body.contains("value=\"mini-bageri\" checked"));
}

#[tokio::test]
async fn catalogue_numbers_filter_and_sort() {
    let (app, _pool, _fx) = test_app().await;
    // KX019-4: 1 800 кг, 2,54 м, 95 €; KX057-6: 5 500 кг, 3,80 м, 160 €
    let only_deep = get(&app, "/katalog?min_dalbochina=3000", None).await;
    assert!(only_deep.body.contains("Kubota KX057-6") && !only_deep.body.contains("Kubota KX019-4"));
    assert!(only_deep.body.contains("<option value=\"3000\" selected>3\u{a0}м</option>"));

    let cheap = get(&app, "/katalog?max_cena=100", None).await;
    assert!(cheap.body.contains("Kubota KX019-4") && !cheap.body.contains("Kubota KX057-6"));

    let light = get(&app, "/katalog?max_teglo=2000", None).await;
    assert!(light.body.contains("Kubota KX019-4") && !light.body.contains("Kubota KX057-6"));

    let deepest_first = get(&app, "/katalog?sort=dalbochina", None).await;
    let a = deepest_first.body.find("Kubota KX057-6</a>").unwrap();
    let b = deepest_first.body.find("Kubota KX019-4</a>").unwrap();
    assert!(a < b, "deepest machine first");
}

#[tokio::test]
async fn catalogue_ignores_bad_values_and_shows_the_empty_state() {
    let (app, _pool, _fx) = test_app().await;
    let r = get(&app, "/katalog?kategoria=nyama&max_teglo=abc&max_cena=&sort=x&strana=-3", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("Намерихме 2 машини."));

    let none = get(&app, "/katalog?max_teglo=500", None).await;
    assert_eq!(none.status, StatusCode::OK);
    assert!(none.body.contains("Нямаме машина с тези условия"));
    assert!(none.body.contains("Не намерихме машини."));
}

#[tokio::test]
async fn catalogue_htmx_answers_with_a_fragment_and_the_tidy_url() {
    let (app, _pool, _fx) = test_app().await;
    let r = get_htmx(&app, "/katalog?kategoria=midibageri&max_teglo=&min_dalbochina=&max_cena=&sort=cena", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!r.body.contains("<html"), "only a fragment for htmx");
    assert!(r.body.contains("Kubota KX057-6") && !r.body.contains("Kubota KX019-4"));
    // the count and the ruler are replaced out of band
    assert!(r.body.contains("id=\"catalog-found\" hx-swap-oob=\"innerHTML\""));
    assert!(r.body.contains("id=\"catalog-ruler\" hx-swap-oob=\"innerHTML\""));
    // empty fields and the default sort are left out of the address
    assert_eq!(r.headers.get("hx-push-url").unwrap(), "/katalog?kategoria=midibageri");
    assert_eq!(r.headers.get(header::VARY).unwrap(), "HX-Request");
}

#[tokio::test]
async fn catalogue_pages_through_the_seeded_fleet() {
    let (app, _pool) = seeded_app().await;
    let first = get(&app, "/katalog", None).await;
    assert!(first.body.contains("Намерихме 14 машини, показваме 1–12."));
    assert!(first.body.contains("href=\"/katalog?strana=2\""));
    let second = get_htmx(&app, "/katalog?strana=2", None).await;
    assert!(second.body.contains("показваме 13–14."));
    assert_eq!(second.headers.get("hx-push-url").unwrap(), "/katalog?strana=2");
    assert_eq!(second.body.matches("class=\"mcard\"").count(), 2);
}

#[tokio::test]
async fn prices_page_uses_the_pricing_service() {
    let (app, _pool) = seeded_app().await;
    let r = get(&app, "/ceni", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("<title>Цени и условия: Багериста</title>"));
    // the worked example is architecture §4.4 (Friday to Thursday, operator, small hammer, 20 km)
    assert!(r.body.contains("2\u{a0}773,20\u{a0}€"));
    assert!(r.body.contains("−123,00\u{a0}€"));
    // discount tiers and transport come from services::pricing
    assert!(r.body.contains("7–13 дни"));
    assert!(r.body.contains("<b>15\u{a0}%</b>"));
    assert!(r.body.contains("154,00\u{a0}€"), "20 km for a light machine: 2 × (45 + 20 × 1,60)");
    // every machine has a row in the price list
    assert_eq!(r.body.matches("class=\"table__name\"").count(), 14);
    assert!(r.body.contains("Хидравличен чук (малък)"));
}

#[tokio::test]
async fn about_and_contacts_pages() {
    let (app, _pool) = seeded_app().await;
    let about = get(&app, "/za-nas", None).await;
    assert_eq!(about.status, StatusCode::OK);
    assert!(about.body.contains("Всички класове в един мащаб"));
    assert!(about.body.contains("от 1\u{a0}120 до 30\u{a0}000\u{a0}кг"));
    assert!(about.body.contains("Защо при нас"));
    assert!(about.body.contains("aria-current=\"page\">За нас"));

    let contacts = get(&app, "/kontakti", None).await;
    assert_eq!(contacts.status, StatusCode::OK);
    assert!(contacts.body.contains("tel:+35932641280"));
    assert!(contacts.body.contains("Схема на подхода към склада"));
    assert!(contacts.body.contains("ЕИК"));
    assert_eq!(contacts.body.matches("<span class=\"contacts__tag\">днес</span>").count(), 1);
}
