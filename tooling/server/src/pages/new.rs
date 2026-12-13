use super::{COVER, Detail, Item, Row, SITE, SMALL_COVER, joined, linked_data, render};
use crate::{Loaded, edits::NEW, not_found, shelf::Shelf};
use askama::Template;
use axum::{extract::Path, response::Response};
use bookinfo::offline::languages::english_name;
use serde_json::json;

const LISTED: [(&str, &str); 7] = [
    ("series", "Series"),
    ("original_title", "Original title"),
    ("translator", "Translated by"),
    ("publisher", "Publisher"),
    ("page_count", "Pages"),
    ("isbn", "ISBN"),
    ("tag", "Genres"),
];

/// A book that visitors added and that the next catalogue will have.
#[derive(Template)]
#[template(path = "new.html")]
struct NewPage<'a> {
    id: u32,
    title: &'a str,
    cover: String,
    authors: Vec<Item>,
    overview: String,
    description: &'a str,
    details: Vec<Detail>,
    data: String,
}

struct NewBook<'a> {
    shelf: &'a Shelf,
    id: u32,
}

impl<'a> NewBook<'a> {
    fn all(&self, field: &str) -> Vec<&'a str> {
        let edits = self.shelf.changes.about(NEW, self.id);
        edits.filter(|edit| edit.field == field).map(|edit| &*edit.value).collect()
    }

    fn first(&self, field: &str) -> &'a str {
        self.all(field).first().copied().unwrap_or_default()
    }

    fn cover(&self, width: u32) -> String {
        match self.first("cover") {
            "" => String::new(),
            image => format!("/i/{image}/{width}.avif"),
        }
    }

    fn overview(&self) -> String {
        let language = english_name(self.first("language"));
        joined(&[self.first("first_published"), language], " · ")
    }

    fn row(&self) -> Row<'a> {
        let authors = self.all("author").join(", ");
        Row {
            link: format!("/n/{}", self.id),
            title: self.first("title").to_string(),
            subtitle: String::new(),
            author: self.first("author"),
            detail: joined(&[&authors, &self.overview()], " · "),
            rating: String::new(),
            cover: self.cover(SMALL_COVER),
        }
    }
}

/// New books whose title or author has all words, or that are by this author.
pub fn rows<'a>(
    shelf: &'a Shelf,
    is_wanted: impl Fn(&str, &[&str]) -> bool,
) -> Vec<Row<'a>> {
    let books = shelf.changes.new_books().map(|id| NewBook { shelf, id });
    let wanted = books.filter(|book| is_wanted(book.first("title"), &book.all("author")));
    wanted.map(|book| book.row()).collect()
}

pub async fn new_book(Loaded(shelf): Loaded, Path(id): Path<u32>) -> Response {
    let book = NewBook { shelf: &shelf, id };
    let title = book.first("title");
    if title.is_empty() {
        return not_found();
    }
    let authors = book.all("author").into_iter().map(|name| {
        let index = shelf.books.author_of_name(name);
        let link = index.map(|index| format!("/a/{}", shelf.author_number(index)));
        Item { text: name.to_string(), link: link.unwrap_or_default() }
    });
    let details = LISTED.into_iter().map(|(field, label)| {
        let items = book.all(field).into_iter().map(|value| {
            let edit = shelf.changes.about(NEW, id);
            let mut edit = edit.filter(|edit| edit.field == field && edit.value == value);
            let volume = edit.next().map_or("", |edit| &*edit.detail);
            let text = match (field, volume) {
                ("series", volume) if !volume.is_empty() => format!("{value} #{volume}"),
                _ => value.to_string(),
            };
            Item { text, link: String::new() }
        });
        Detail { label, items: items.collect() }
    });
    let data = linked_data(json!({
        "@type": "Book",
        "name": title,
        "url": format!("{SITE}/n/{id}"),
        "author": book.all("author").iter()
            .map(|name| json!({ "@type": "Person", "name": name })).collect::<Vec<_>>(),
        "inLanguage": book.first("language"),
        "datePublished": book.first("first_published"),
        "description": book.first("summary"),
        "isbn": book.first("isbn"),
    }));
    render(NewPage {
        id,
        title,
        cover: book.cover(COVER),
        authors: authors.collect(),
        overview: book.overview(),
        description: book.first("summary"),
        details: details.filter(|detail| !detail.items.is_empty()).collect(),
        data,
    })
}
