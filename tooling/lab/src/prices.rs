use crate::db::{Db, now};
use crate::research::SHELF;
use crate::web::Web;
use scraper::{Html, Selector};
use serde_json::Value;
use std::time::Duration;

pub const STORES: [(&str, &str, &str, &str); 6] = [
    ("Barnes & Noble", "en", "https://www.barnesandnoble.com/s/{}", "USD"),
    ("Booktopia", "en", "https://www.booktopia.com.au/book/{}.html", "AUD"),
    ("Les Libraires", "fr", "https://www.leslibraires.fr/livre/{}", "EUR"),
    ("Todos tus libros", "es ca", "https://www.todostuslibros.com/libros/x_{}", "EUR"),
    ("Libraccio", "it", "https://www.libraccio.it/libro/{}/", "EUR"),
    ("Hoepli", "it", "https://www.hoepli.it/libro/x/{}.html", "EUR"),
];

const RECHECK: i64 = 25 * 86_400;
const GAP: Duration = Duration::from_secs(300);
const MAX_PRICE: f64 = 10_000.0;

pub struct Price {
    pub work: String,
    pub store: String,
    pub isbn: String,
    pub amount: String,
    pub currency: String,
    pub url: String,
    pub fetched: i64,
}

fn serves(codes: &str, code: &str) -> bool {
    codes.split(' ').any(|known| known == code)
}

fn digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

fn amount(value: &Value) -> Option<String> {
    let text = match value {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        _ => return None,
    };
    let kept: String = text
        .chars()
        .filter(|&found| found.is_ascii_digit() || ",.".contains(found))
        .collect();
    let (whole, fraction) = match kept.rfind([',', '.']) {
        Some(at) if kept.len() - at <= 3 => (&kept[..at], &kept[at + 1..]),
        _ => (kept.as_str(), "0"),
    };
    let whole = digits(whole);
    let number = format!("{whole}.{fraction}").parse::<f64>().ok();
    let number = number.filter(|&number| number > 0.0 && number < MAX_PRICE)?;
    Some(format!("{number:.2}"))
}

fn currency(value: Option<&Value>, fallback: &str) -> Option<String> {
    let code = value.and_then(Value::as_str).unwrap_or(fallback).trim();
    let valid = code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_uppercase());
    valid.then(|| code.to_string())
}

fn field<'a>(object: &'a Value, name: &str) -> Option<&'a Value> {
    let map = object.as_object()?;
    map.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value)
}

fn offer_price(offers: &Value, fallback: &str) -> Option<(String, String)> {
    if let Value::Array(items) = offers {
        return items.iter().find_map(|offer| offer_price(offer, fallback));
    }
    let specification = field(offers, "priceSpecification");
    let price = ["price", "lowPrice"]
        .iter()
        .find_map(|name| field(offers, name))
        .or_else(|| specification.and_then(|found| field(found, "price")))?;
    let code = field(offers, "priceCurrency")
        .or_else(|| specification.and_then(|found| field(found, "priceCurrency")));
    Some((amount(price)?, currency(code, fallback)?))
}

fn names_other_book(object: &Value, isbn: &str) -> bool {
    let codes: Vec<String> = ["isbn", "gtin13", "gtin", "sku"]
        .iter()
        .filter_map(|name| field(object, name)?.as_str().map(digits))
        .filter(|code| code.len() == 13)
        .collect();
    !codes.is_empty() && !codes.iter().any(|code| code == isbn)
}

fn find_offer(value: &Value, isbn: &str, fallback: &str) -> Option<(String, String)> {
    match value {
        Value::Array(items) => {
            items.iter().find_map(|item| find_offer(item, isbn, fallback))
        }
        Value::Object(map) => {
            let own = field(value, "offers")
                .filter(|_| !names_other_book(value, isbn))
                .and_then(|offers| offer_price(offers, fallback));
            own.or_else(|| map.values().find_map(|item| find_offer(item, isbn, fallback)))
        }
        _ => None,
    }
}

fn microdata(document: &Html, fallback: &str) -> Option<(String, String)> {
    let read = |selector: &str| {
        let selector = Selector::parse(selector).expect("selector");
        let element = document.select(&selector).next()?;
        let content = element.value().attr("content").map(String::from);
        Some(content.unwrap_or_else(|| element.text().collect()))
    };
    let price = amount(&Value::String(read("[itemprop=price]")?))?;
    let code = read("[itemprop=priceCurrency]").map(Value::String);
    Some((price, currency(code.as_ref(), fallback)?))
}

pub fn offer(html: &str, isbn: &str, fallback: &str) -> Option<(String, String)> {
    if !digits(html).contains(isbn) {
        return None;
    }
    let document = Html::parse_document(html);
    let scripts =
        Selector::parse("script[type='application/ld+json']").expect("selector");
    let found = document
        .select(&scripts)
        .filter_map(|script| {
            serde_json::from_str(&script.text().collect::<String>()).ok()
        })
        .find_map(|data: Value| find_offer(&data, isbn, fallback));
    found.or_else(|| microdata(&document, fallback))
}

pub fn first_isbn(work: &Value) -> Option<String> {
    let listed = work["isbns"].as_array().into_iter().flatten();
    let editions = work["editions"].as_array().into_iter().flatten();
    listed
        .chain(editions.map(|edition| &edition["isbn"]))
        .filter_map(Value::as_str)
        .map(digits)
        .find(|isbn| isbn.len() == 13)
}

async fn isbns(web: &Web, id: &str) -> Vec<(String, String)> {
    let Some(work) = web.json(&format!("{SHELF}/api/v1/works/{id}")).await else {
        return Vec::new();
    };
    let wanted = |code: &str| STORES.iter().any(|store| serves(store.1, code));
    let mut found = Vec::new();
    for entry in work["languages"].as_array().into_iter().flatten() {
        let Some(code) = entry["language"].as_str().filter(|code| wanted(code)) else {
            continue;
        };
        let url = format!("{SHELF}/api/v1/works/{id}?language={code}");
        let isbn = web.json(&url).await.as_ref().and_then(first_isbn);
        found.extend(isbn.map(|isbn| (code.to_string(), isbn)));
    }
    found
}

pub async fn collect(db: &Db, web: &Web, id: &str) -> usize {
    let mut kept = 0;
    for (code, isbn) in isbns(web, id).await {
        let stores = STORES.iter().filter(|store| serves(store.1, &code));
        for (store, _, template, fallback) in stores {
            let url = template.replace("{}", &isbn);
            let Some(html) = web.page(&url).await else { continue };
            let Some((amount, currency)) = offer(&html, &isbn, fallback) else {
                continue;
            };
            let (work, store, isbn) = (id.to_string(), store.to_string(), isbn.clone());
            db.store_price(&Price {
                work,
                store,
                isbn,
                amount,
                currency,
                url,
                fetched: now(),
            });
            kept += 1;
        }
    }
    db.mark_priced(id);
    kept
}

pub async fn keep_collecting(lab: std::sync::Arc<crate::campaign::Lab>) {
    loop {
        if let Some(id) = lab.db.unpriced(RECHECK) {
            let kept = collect(&lab.db, &lab.web, &id).await;
            eprintln!("lab prices: work {id}, {kept} prices");
        }
        tokio::time::sleep(GAP).await;
    }
}
