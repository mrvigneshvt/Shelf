mod author;
mod book;
mod lists;
mod new;

pub use author::author_or_photo;
pub use book::book_or_cover;
pub use lists::{isbn, language, random, search, series};
pub use new::new_book;

use crate::{Loaded, MAX_PAGE, Site, moved, not_found, shelf::Shelf};
use askama::Template;
use axum::{
    Extension,
    extract::{Path, Query},
    response::{Html, IntoResponse, Redirect, Response},
};
use bookinfo::offline::{
    books::Edition,
    facts::{About, Fact},
    languages::english_name,
    names::record_page,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::Arc;

const PER_PAGE: usize = 50;
const MIN_RATINGS: u32 = 5;
const SMALL_COVER: u32 = 160;
const COVER: u32 = 320;
const SMALL_PHOTO: u32 = 96;
const PHOTO: u32 = 192;
pub const SITE: &str = "https://shlf.bid";

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Parameters {
    q: String,
    p: usize,
}

/// A book in a list.
struct Row<'a> {
    link: String,
    title: String,
    subtitle: String,
    author: &'a str,
    detail: String,
    rating: String,
    cover: String,
}

struct Link<'a> {
    label: &'a str,
    url: String,
}

struct Item {
    text: String,
    link: String,
}

struct Detail {
    label: &'static str,
    items: Vec<Item>,
}

/// The same book or bio in another language.
struct Other<'a> {
    code: &'a str,
    link: String,
    title: String,
    text: String,
}

impl Other<'_> {
    fn language(&self) -> &'static str {
        english_name(self.code)
    }
}

fn render(template: impl Template) -> Response {
    match template.render() {
        Ok(page) => Html(page).into_response(),
        Err(error) => panic!("template does not render: {error}"),
    }
}

fn row<'a>(shelf: &'a Shelf, number: u32) -> Row<'a> {
    let (edition, card) = shelf.card(number);
    let credits = shelf.credits(edition, &card);
    let names = credits.iter().take(2).map(|(_, name)| *name);
    let names = names.collect::<Vec<_>>().join(", ");
    let year = year(shelf, edition);
    let language = english_name(shelf.books.code(edition.language));
    let series = shelf.series_label(edition).unwrap_or_default();
    let rating = (edition.ratings >= MIN_RATINGS).then(|| edition.rating());
    Row {
        link: shelf.link(edition),
        title: card.title.to_string(),
        subtitle: card.subtitle.to_string(),
        author: credits.first().map_or("", |(_, name)| name),
        detail: joined(&[&names, &year, language, &series], " · "),
        rating: rating.map(|rating| format!("★ {rating:.1}")).unwrap_or_default(),
        cover: shelf.cover(edition, SMALL_COVER).unwrap_or_default(),
    }
}

/// The year of an edition, empty if unknown.
fn year(shelf: &Shelf, edition: &Edition) -> String {
    match shelf.year(edition) {
        0 => String::new(),
        year => year.to_string(),
    }
}

/// The texts that are not empty, with a separator between them.
fn joined(texts: &[&str], separator: &str) -> String {
    let texts = texts.iter().copied().filter(|text| !text.is_empty());
    texts.collect::<Vec<_>>().join(separator)
}

/// A number with commas between thousands.
fn grouped(number: u32) -> String {
    let digits = number.to_string();
    let first = digits.len() % 3;
    let (first, rest) = digits.split_at(first);
    let rest =
        rest.as_bytes().chunks(3).map(|three| str::from_utf8(three).unwrap_or_default());
    joined(&[&[first], &rest.collect::<Vec<_>>()[..]].concat(), ",")
}

fn counted(count: usize, thing: &str) -> String {
    format!("{} {thing}{}", grouped(count as u32), if count == 1 { "" } else { "s" })
}

/// A part of a long list and the addresses around it.
struct Pager {
    shown: std::ops::Range<usize>,
    link: String,
    previous: Option<String>,
    next: Option<String>,
}

impl Pager {
    fn new(base: &str, page: usize, total: usize) -> Option<Pager> {
        let start = page * PER_PAGE;
        let end = total.min(start + PER_PAGE);
        (page == 0 || start < total).then(|| Pager {
            shown: start..end,
            link: page_link(base, page),
            previous: page.checked_sub(1).map(|page| page_link(base, page)),
            next: (end < total).then(|| page_link(base, page + 1)),
        })
    }
}

fn page_link(base: &str, page: usize) -> String {
    let separator = if base.contains('?') { '&' } else { '?' };
    if page == 0 { base.to_string() } else { format!("{base}{separator}p={page}") }
}

fn alternates(
    shelf: &Shelf,
    base: &str,
    languages: impl Iterator<Item = u8>,
) -> Vec<(String, String)> {
    let codes = languages.map(|language| shelf.books.code(language).to_string());
    codes.map(|code| (code.clone(), format!("{base}/{code}"))).collect()
}

/// Links to the records behind identifiers like `viaf:12345`, then researched links.
fn external_links<'a>(identifiers: &[String], about: &'a About) -> Vec<Link<'a>> {
    let mut links: Vec<Link> = Vec::new();
    for (source, id) in identifiers.iter().filter_map(|text| text.split_once(':')) {
        let Some((label, url)) = record_page(source, id) else { continue };
        if !links.iter().any(|known| known.label == label) {
            links.push(Link { label, url });
        }
    }
    for (label, url) in about.links().filter(|(label, _)| !label.is_empty()) {
        if !links.iter().any(|known| known.label == label) {
            links.push(Link { label, url: url.to_string() });
        }
    }
    links
}

/// Structured data for search engines, without empty values, safe inside a script.
fn linked_data(value: Value) -> String {
    let is_filled = |value: &Value| match value {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        _ => true,
    };
    let Value::Object(fields) = value else { return String::new() };
    let mut fields: Map<String, Value> =
        fields.into_iter().filter(|(_, value)| is_filled(value)).collect();
    fields.insert("@context".into(), json!("https://schema.org"));
    Value::Object(fields).to_string().replace('<', "\\u003c")
}

fn named(about: &About, field: &str, kind: &str) -> Vec<Value> {
    about.all(field).map(|fact| json!({ "@type": kind, "name": fact.value })).collect()
}

/// The number and the language of addresses like `/b/123/en`.
fn number_and_code(path: &str) -> Option<(u32, Option<&str>)> {
    let (number, code) = match path.split_once('/') {
        Some((number, code)) if !code.contains('/') => (number, Some(code)),
        Some(_) => return None,
        None => (path, None),
    };
    Some((number.parse().ok()?, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_cut_into_linked_pages() {
        let first = Pager::new("/l/en", 0, 120).unwrap();
        assert_eq!((first.shown, first.link.as_str()), (0..50, "/l/en"));
        assert_eq!((first.previous, first.next.as_deref()), (None, Some("/l/en?p=1")));
        let last = Pager::new("/l/en", 2, 120).unwrap();
        assert_eq!((last.shown, last.next), (100..120, None));
        assert_eq!(last.previous.as_deref(), Some("/l/en?p=1"));
        assert!(Pager::new("/l/en", 3, 120).is_none());
        assert!(Pager::new("/l/en", 0, 0).is_some());
    }

    #[test]
    fn numbers_are_grouped() {
        assert_eq!(
            [grouped(7), grouped(1000), grouped(1234567)],
            ["7", "1,000", "1,234,567"]
        );
        assert_eq!([counted(1, "book"), counted(2, "book")], ["1 book", "2 books"]);
    }
}
