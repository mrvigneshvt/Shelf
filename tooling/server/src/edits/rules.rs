use super::page::{Page, has_compact_script, is_mark};
use bookinfo::offline::{isbn::isbn_key, languages::english_name};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

pub const MAX_EDITS: usize = 50;
const MAX_NAME: usize = 100;
const MAX_TITLE: usize = 300;
const MAX_WORDS: usize = 12;
const TEXT_LENGTH: RangeInclusive<usize> = 20..=4000;
const MAX_ADDRESS: usize = 400;
const PAGE_WORDS: [&str; 9] = [
    "page", "pages", "seiten", "páginas", "pagine", "paginas", "pagina", "sidor", "stron",
];

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Name,
    Title,
    /// Sentences in the language of the edit.
    Text,
    Pages,
    Year,
    Date,
    Language,
    Audience,
    Address,
    Isbn,
    Format,
    /// The number of another book or author.
    Number,
    /// Only `yes`.
    Yes,
    /// The name of an image that was uploaded before, or `none`.
    Image,
}

#[derive(Clone, Copy, PartialEq)]
enum Detail {
    None,
    Volume,
    Language,
    /// The name of the site a link leads to.
    Site,
    /// What someone did for a book.
    Role,
    /// The number of an author who has a page.
    Author,
    /// One of these, and the edit names a year.
    OneOf(&'static [&'static str]),
}

struct Rule {
    kind: &'static str,
    field: &'static str,
    shape: Shape,
    detail: Detail,
    /// Whether a book or author has only one, texts one per language.
    single: bool,
}

const RESULTS: Detail = Detail::OneOf(&["won", "shortlisted", "nominated"]);
const ADAPTATIONS: Detail =
    Detail::OneOf(&["film", "tv", "play", "opera", "musical", "comic", "game"]);

const fn rule(
    kind: &'static str,
    field: &'static str,
    shape: Shape,
    detail: Detail,
    single: bool,
) -> Rule {
    Rule { kind, field, shape, detail, single }
}

const RULES: [Rule; 70] = [
    rule("work", "title", Shape::Title, Detail::None, true),
    rule("work", "author", Shape::Name, Detail::Author, false),
    rule("work", "summary", Shape::Text, Detail::None, true),
    rule("work", "first_published", Shape::Year, Detail::None, true),
    rule("work", "series", Shape::Name, Detail::Volume, true),
    rule("work", "original_title", Shape::Title, Detail::None, true),
    rule("work", "original_language", Shape::Language, Detail::None, true),
    rule("work", "title_translation", Shape::Title, Detail::Language, false),
    rule("work", "translator", Shape::Name, Detail::Language, false),
    rule("work", "illustrator", Shape::Name, Detail::None, false),
    rule("work", "contributor", Shape::Name, Detail::Role, false),
    rule("work", "page_count", Shape::Pages, Detail::None, true),
    rule("work", "main_character", Shape::Name, Detail::None, false),
    rule("work", "setting_place", Shape::Name, Detail::None, false),
    rule("work", "setting_period", Shape::Name, Detail::None, false),
    rule("work", "tag", Shape::Name, Detail::None, false),
    rule("work", "theme", Shape::Name, Detail::None, false),
    rule("work", "form", Shape::Name, Detail::None, true),
    rule("work", "audience", Shape::Audience, Detail::None, true),
    rule("work", "award", Shape::Name, RESULTS, false),
    rule("work", "adaptation", Shape::Title, ADAPTATIONS, false),
    rule("work", "related_work", Shape::Title, Detail::None, false),
    rule("work", "link", Shape::Address, Detail::Site, false),
    rule("work", "cover", Shape::Image, Detail::None, true),
    rule("work", MERGED, Shape::Number, Detail::None, true),
    rule("work", "other", Shape::Text, Detail::None, false),
    rule("author", "name", Shape::Name, Detail::None, true),
    rule("author", "bio", Shape::Text, Detail::None, true),
    rule("author", "born", Shape::Date, Detail::None, true),
    rule("author", "birthplace", Shape::Name, Detail::None, true),
    rule("author", "died", Shape::Date, Detail::None, true),
    rule("author", "deathplace", Shape::Name, Detail::None, true),
    rule("author", "nationality", Shape::Name, Detail::None, false),
    rule("author", "occupation", Shape::Name, Detail::None, false),
    rule("author", "education", Shape::Name, Detail::None, false),
    rule("author", "writing_language", Shape::Language, Detail::None, false),
    rule("author", "movement", Shape::Name, Detail::None, false),
    rule("author", "influence", Shape::Name, Detail::None, false),
    rule("author", "pseudonym", Shape::Name, Detail::None, false),
    rule("author", "legal_name", Shape::Name, Detail::None, true),
    rule("author", "award", Shape::Name, RESULTS, false),
    rule("author", "missing_work", Shape::Title, Detail::None, false),
    rule("author", "link", Shape::Address, Detail::Site, false),
    rule("author", "photo", Shape::Image, Detail::None, true),
    rule("author", MERGED, Shape::Number, Detail::None, true),
    rule("author", "other", Shape::Text, Detail::None, false),
    rule(SERIES, "name", Shape::Title, Detail::None, true),
    rule(SERIES, "summary", Shape::Text, Detail::None, true),
    rule(EDITION, "isbn", Shape::Isbn, Detail::None, true),
    rule(EDITION, "year", Shape::Year, Detail::None, true),
    rule(EDITION, "publisher", Shape::Title, Detail::None, true),
    rule(EDITION, "format", Shape::Format, Detail::None, true),
    rule(EDITION, "pages", Shape::Pages, Detail::None, true),
    rule(EDITION, "language", Shape::Language, Detail::None, true),
    rule(EDITION, "translator", Shape::Name, Detail::None, true),
    rule(EDITION, "narrator", Shape::Name, Detail::None, true),
    rule("new", "title", Shape::Title, Detail::None, true),
    rule("new", "author", Shape::Name, Detail::None, false),
    rule("new", "language", Shape::Language, Detail::None, true),
    rule("new", "first_published", Shape::Year, Detail::None, true),
    rule("new", "summary", Shape::Text, Detail::None, true),
    rule("new", "cover", Shape::Image, Detail::None, true),
    rule("new", "isbn", Shape::Isbn, Detail::None, false),
    rule("new", "publisher", Shape::Name, Detail::None, false),
    rule("new", "page_count", Shape::Pages, Detail::None, true),
    rule("new", "series", Shape::Name, Detail::Volume, true),
    rule("new", "translator", Shape::Name, Detail::Language, false),
    rule("new", "original_title", Shape::Title, Detail::None, true),
    rule("new", "tag", Shape::Name, Detail::None, false),
    rule("new", DELETED, Shape::Yes, Detail::None, true),
];
/// Fields of the catalogue with a value for every language.
const WRITTEN: [&str; 5] = ["title", "summary", "cover", "name", "bio"];
pub const WORK: &str = "work";
pub const AUTHOR: &str = "author";
/// A book the catalogue does not have.
pub const NEW: &str = "new";
/// A series, by the number of its first book.
pub const SERIES: &str = "series";
/// One printing of a book, by its ISBN.
pub const EDITION: &str = "edition";
/// Takes a book that readers added away again.
pub const DELETED: &str = "deleted";
/// Says that this is the same as another book or author, which stays.
pub const MERGED: &str = "merged_into";
/// In place of an image: the one there is wrong.
pub const NO_IMAGE: &str = "none";
pub const ROLES: [(&str, &str); 6] = [
    ("editor", "Edited by"),
    ("narrator", "Narrated by"),
    ("foreword", "Foreword by"),
    ("afterword", "Afterword by"),
    ("cover artist", "Cover by"),
    ("photographer", "Photographs by"),
];
const FORMATS: [&str; 6] =
    ["Hardcover", "Paperback", "Ebook", "Audiobook", "Comic", "Mass market"];
pub const NEEDED: [&str; 3] = ["title", "author", "language"];
/// Notes for the one who checks, shown on no page.
pub const OTHER: &str = "other";

/// A new value, a better one for `old`, or without `value` the removal of `old`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Edit {
    pub kind: String,
    pub id: u32,
    pub field: String,
    pub value: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub old: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    /// Of texts, titles and names.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub language: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// The ISBN of the edition that is changed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub edition: String,
}

/// What reading the source of an edit showed.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Check {
    Proven,
    /// The source says something else, or is about something else.
    Doubtful,
    /// Nobody read the source, or no program can judge the edit.
    Open,
}

pub fn fields(kind: &str) -> impl Iterator<Item = &'static str> {
    RULES.iter().filter(move |rule| rule.kind == kind).map(|rule| rule.field)
}

pub fn is_written(kind: &str, field: &str) -> bool {
    [WORK, AUTHOR, SERIES].contains(&kind) && WRITTEN.contains(&field)
}

/// The series of a book can be called differently in every language.
fn can_be_written(kind: &str, field: &str) -> bool {
    kind == WORK && field == SERIES
}

pub fn is_single(kind: &str, field: &str) -> bool {
    let mut rules = RULES.iter();
    rules.any(|rule| rule.kind == kind && rule.field == field && rule.single)
}

impl Edit {
    fn rule(&self) -> Option<&'static Rule> {
        RULES.iter().find(|rule| rule.kind == self.kind && rule.field == self.field)
    }

    /// What is wrong with the form of the edit.
    pub fn flaw(&self) -> Option<&'static str> {
        let Some(rule) = self.rule() else { return Some("this field cannot be edited") };
        let is_source = self.source.is_empty() || is_address(&self.source);
        if !is_source {
            return Some("the source is not a web address starting with https://");
        }
        let has_language = is_language(&self.language);
        let is_right = match is_written(rule.kind, rule.field) {
            true => has_language,
            false if can_be_written(rule.kind, rule.field) => {
                has_language || self.language.is_empty()
            }
            false => self.language.is_empty(),
        };
        if !is_right {
            return Some("the language is missing or not known");
        }
        if (rule.kind == EDITION) != is_isbn(&self.edition) {
            return Some("an edition needs its ISBN with 13 digits");
        }
        if self.value.is_empty() {
            let is_kept = ["title", "name"].contains(&rule.field);
            let is_empty = self.old.is_empty() || is_kept;
            return is_empty.then_some("there is no value");
        }
        let is_value = match rule.shape {
            Shape::Name => is_name(&self.value),
            Shape::Title => is_line(&self.value, MAX_TITLE),
            Shape::Text => is_text(&self.value),
            Shape::Pages => number(&self.value).is_some_and(|pages| pages <= 9999),
            Shape::Year => year_of(&self.value).is_some() && self.value.len() == 4,
            Shape::Date => date(&self.value).is_some(),
            Shape::Language => is_language(&self.value),
            Shape::Audience => AUDIENCES.contains(&self.value.as_str()),
            Shape::Address => is_address(&self.value),
            Shape::Isbn => isbn_key(&self.value).is_some(),
            Shape::Format => FORMATS.contains(&self.value.as_str()),
            Shape::Number => number(&self.value).is_some(),
            Shape::Yes => self.value == "yes",
            Shape::Image => is_image(&self.value) || self.value == NO_IMAGE,
        };
        if !is_value {
            return Some(match rule.shape {
                Shape::Text => "texts have 20 to 4000 letters, no links and no markup",
                Shape::Date => "dates look like 1912 or 1912-11-12",
                Shape::Year => "years have four digits",
                _ => "the value does not have the form of this field",
            });
        }
        let is_detail = match rule.detail {
            Detail::None => self.detail.is_empty(),
            Detail::Volume => {
                self.detail.is_empty()
                    || number(&self.detail).is_some_and(|volume| volume <= 999)
            }
            Detail::Language => {
                is_language(&self.detail)
                    || self.detail.is_empty() && self.field != "title_translation"
            }
            Detail::Site => is_name(&self.detail),
            Detail::Role => ROLES.iter().any(|(role, _)| *role == self.detail),
            Detail::Author => self.detail.is_empty() || number(&self.detail).is_some(),
            Detail::OneOf(known) => known.contains(&self.detail.as_str()),
        };
        if !is_detail {
            return Some("the detail does not fit this field");
        }
        let has_year = self.year.is_some_and(|year| (1..=2100).contains(&year));
        let wants_year = matches!(rule.detail, Detail::OneOf(_));
        match (wants_year, self.year) {
            (true, _) if !has_year => Some("this field needs a year"),
            (false, Some(_)) => Some("this field has no year"),
            _ => None,
        }
    }

    /// Whether visitors have to say where they know it from.
    pub fn needs_source(&self) -> bool {
        let is_own_text = ["summary", "cover", "photo", MERGED, DELETED, OTHER]
            .contains(&self.field.as_str());
        !is_own_text && !self.value.is_empty()
    }

    pub fn can_be_proven(&self) -> bool {
        let shape = self.rule().map(|rule| rule.shape);
        let is_known = [WORK, AUTHOR].contains(&self.kind.as_str());
        let shape = shape.filter(|_| is_known && !self.value.is_empty());
        let is_judged =
            [Shape::Text, Shape::Address, Shape::Audience, Shape::Image, Shape::Number];
        shape.is_some_and(|shape| !is_judged.contains(&shape))
    }

    /// Whether the page states the value, its detail and its year.
    pub fn is_proven(&self, page: &Page) -> bool {
        let Some(rule) = self.rule() else { return false };
        let states_value = match rule.shape {
            Shape::Pages => page.states_near(&self.value, &PAGE_WORDS),
            Shape::Language => page.states(english_name(&self.value)),
            Shape::Date => date(&self.value).is_some_and(|(year, day)| {
                page.states(year) && day.is_none_or(|day| page.states(day))
            }),
            _ => page.states(&self.value),
        };
        let states_volume = rule.detail != Detail::Volume
            || self.detail.is_empty()
            || page.states(&self.detail);
        let states_year = self.year.is_none_or(|year| page.states(&year.to_string()));
        states_value && states_volume && states_year
    }
}

fn is_isbn(text: &str) -> bool {
    text.len() == 13
        && text.bytes().all(|byte| byte.is_ascii_digit())
        && isbn_key(text).is_some()
}

pub fn is_image(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

const AUDIENCES: [&str; 4] = ["children", "middle-grade", "young-adult", "adult"];

fn is_address(text: &str) -> bool {
    let is_plain =
        |character: char| !character.is_whitespace() && !"<>\"'".contains(character);
    let host = Url::parse(text).ok().and_then(|url| {
        let is_web = url.scheme() == "https" && url.username().is_empty();
        url.domain().filter(|_| is_web).map(str::to_string)
    });
    text.len() <= MAX_ADDRESS
        && text.chars().all(is_plain)
        && host.is_some_and(|host| host.contains('.'))
}

fn has_address(text: &str) -> bool {
    let lowered = text.to_lowercase();
    ["http", "www.", "://", ".com", ".net", ".org", ".ru", ".io", "@"]
        .iter()
        .any(|part| lowered.contains(part))
}

/// Characters that change how others are shown, and those of markup.
fn is_hidden(character: char) -> bool {
    matches!(character, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}' | '<' | '>')
        || character.is_control()
}

fn is_line(value: &str, length: usize) -> bool {
    value.trim() == value
        && (1..=length).contains(&value.chars().count())
        && value.chars().any(char::is_alphanumeric)
        && !value.chars().any(is_hidden)
        && !has_address(value)
}

fn is_text(value: &str) -> bool {
    value.trim() == value
        && TEXT_LENGTH.contains(&value.chars().count())
        && !value.chars().any(|character| is_hidden(character) && character != '\n')
        && !has_address(value)
}

/// A short name: no addresses, markup, invisible characters or sentences.
fn is_name(value: &str) -> bool {
    let is_usual = |character: char| {
        character.is_alphanumeric()
            || " '’.,:;!?&()-–—/\"“”„«»·・ー々".contains(character)
    };
    let minimum = if has_compact_script(value) { 1 } else { 2 };
    is_line(value, MAX_NAME)
        && value.chars().count() >= minimum
        && !value.contains("  ")
        && value.split(' ').count() <= MAX_WORDS
        && value.chars().any(char::is_alphabetic)
        && value.chars().all(|character| is_usual(character) || is_mark(character))
}

fn is_language(code: &str) -> bool {
    english_name(code) != english_name("")
}

fn number(text: &str) -> Option<u32> {
    let number = text.parse::<u32>().ok().filter(|&number| number > 0)?;
    (number.to_string() == text).then_some(number)
}

fn year_of(text: &str) -> Option<&str> {
    let year = text.get(..4).filter(|year| year.bytes().all(|b| b.is_ascii_digit()))?;
    (1..=2100).contains(&year.parse::<u32>().ok()?).then_some(year)
}

/// `1912` or `1912-11-12` as year and day without leading zeros.
fn date(text: &str) -> Option<(&str, Option<&str>)> {
    let year = year_of(text)?;
    if text.len() == 4 {
        return Some((year, None));
    }
    let (month, day) = text.get(4..)?.strip_prefix('-')?.split_once('-')?;
    let within = |part: &str, max: u32| {
        let is_number = part.len() == 2 && part.bytes().all(|b| b.is_ascii_digit());
        is_number && part.parse().is_ok_and(|number| (1..=max).contains(&number))
    };
    let is_date = within(month, 12) && within(day, 31);
    is_date.then(|| (year, Some(day.trim_start_matches('0'))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn edit(kind: &str, field: &str, value: &str, detail: &str) -> Edit {
        Edit {
            kind: kind.into(),
            id: 1,
            field: field.into(),
            value: value.into(),
            detail: detail.into(),
            ..Edit::default()
        }
    }

    #[test]
    fn values_have_the_form_of_their_field() {
        for (field, value, detail) in [
            ("main_character", "Mira Tollander", ""),
            ("main_character", "葉村譲", ""),
            ("series", "The Harbour", "3"),
            ("page_count", "318", ""),
            ("first_published", "1964", ""),
            ("original_language", "de", ""),
        ] {
            assert_eq!(edit("work", field, value, detail).flaw(), None, "{value}");
        }
        for (field, value, detail) in [
            ("cover", "A very good book", ""),
            ("link", "https://example.com", ""),
            ("link", "http://example.com/a", "Example"),
            ("link", "javascript:alert(1)", "Example"),
            ("link", "https://127.0.0.1/", "Example"),
            ("audience", "everyone", ""),
            ("main_character", "Buy at example.com", ""),
            ("main_character", "<b>Mira</b>", ""),
            ("main_character", "Mira\u{202e}", ""),
            ("main_character", "", ""),
            ("main_character", "a b c d e f g h i j k l m", ""),
            ("series", "The Harbour", "third"),
            ("page_count", "0318", ""),
            ("first_published", "1964-01-01", ""),
            ("original_language", "xx", ""),
            ("title_translation", "Der Hafen", ""),
            ("award", "Golden Anchor", "won"),
        ] {
            assert!(edit("work", field, value, detail).flaw().is_some(), "{value}");
        }
        assert!(edit("author", "born", "1912-11-12", "").flaw().is_none());
        assert!(edit("author", "born", "1912-13-12", "").flaw().is_some());
        assert!(edit("author", "page_count", "318", "").flaw().is_some());
    }

    #[test]
    fn texts_name_their_language_and_hold_no_links() {
        let text = |field: &str, value: &str, language: &str| {
            let edit = edit("work", field, value, "");
            Edit { language: language.into(), ..edit }.flaw()
        };
        let summary = "Mira sails home.\nThe harbour is gone.";
        assert_eq!(text("summary", summary, "en"), None);
        assert_eq!(text("title", "The Harbour", "en"), None);
        for (field, value, language) in [
            ("summary", summary, ""),
            ("summary", summary, "xx"),
            ("summary", "Too short.", "en"),
            ("summary", "Buy it now at https://example.com today", "en"),
            ("summary", "A <b>bold</b> tale of the old harbour", "en"),
            ("title", "", "en"),
            ("cover", "../../etc/passwd", "en"),
            ("page_count", "318", "en"),
        ] {
            assert!(text(field, value, language).is_some(), "{field} {value}");
        }
    }

    #[test]
    fn editions_have_an_isbn_and_only_editions() {
        let pages = |kind: &str, field: &str, isbn: &str| {
            Edit { edition: isbn.into(), ..edit(kind, field, "262", "") }.flaw()
        };
        assert_eq!(pages("edition", "pages", "9783161484100"), None);
        assert!(pages("edition", "pages", "").is_some());
        assert!(pages("edition", "pages", "9783161484101").is_some(), "wrong digit");
        assert!(pages("edition", "pages", "3-16-148410-X").is_some());
        assert!(pages("work", "page_count", "9783161484100").is_some());
    }

    #[test]
    fn values_can_be_removed_but_titles_only_replaced() {
        let removal = |field: &str, old: &str, language: &str| {
            let edit = edit("work", field, "", "");
            Edit { old: old.into(), language: language.into(), ..edit }.flaw()
        };
        assert_eq!(removal("main_character", "Mira", ""), None);
        assert!(removal("main_character", "", "").is_some());
        assert!(removal("title", "The Harbour", "en").is_some());
    }

    #[test]
    fn pages_prove_whole_words_only() {
        let page = Page::new(
            "The Harbour",
            "<p>Mira <b>Tollander</b> sails in 1964. <i>318 pages</i>, 7 boats.",
        );
        let proven = |field, value| edit("work", field, value, "").is_proven(&page);
        assert!(proven("main_character", "Mira Tollander"));
        assert!(!proven("main_character", "Mira Toll"));
        assert!(!proven("main_character", "Tollander Mira"));
        assert!(proven("first_published", "1964"));
        assert!(proven("page_count", "318"));
        assert!(!proven("page_count", "1964"), "a number that counts no pages");
    }

    #[test]
    fn the_published_schema_lists_the_same_fields() {
        let schema = include_str!("../../static/edit.schema.json");
        let schema: Value = serde_json::from_str(schema).unwrap();
        for kind in [WORK, AUTHOR, NEW, SERIES, EDITION] {
            let listed = schema["$defs"][kind]["properties"]["field"]["enum"].clone();
            let listed: Vec<String> = serde_json::from_value(listed).unwrap();
            let rules = RULES.iter().filter(|rule| rule.kind == kind);
            assert_eq!(listed, rules.map(|rule| rule.field).collect::<Vec<_>>());
        }
        let limit = &schema["properties"]["edits"]["maxItems"];
        assert_eq!(limit.as_u64(), Some(MAX_EDITS as u64));
    }
}
