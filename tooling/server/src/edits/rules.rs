use super::page::{Page, has_compact_script, normalized};
use bookinfo::offline::languages::english_name;
use serde::{Deserialize, Serialize};

pub const MAX_EDITS: usize = 20;
pub const MAX_SOURCES: usize = 3;
const MAX_VALUE: usize = 100;
const MAX_WORDS: usize = 12;
const PAGE_WORDS: [&str; 9] = [
    "page", "pages", "seiten", "páginas", "pagine", "paginas", "pagina", "sidor", "stron",
];

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Name,
    Pages,
    Year,
    Date,
    Language,
}

#[derive(Clone, Copy, PartialEq)]
enum Detail {
    None,
    Volume,
    Language,
    /// One of these, and the edit names a year.
    OneOf(&'static [&'static str]),
}

struct Rule {
    kind: &'static str,
    field: &'static str,
    shape: Shape,
    detail: Detail,
    /// Whether a book or author has only one.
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

/// Only what a page can prove. Descriptions, links and opinions are not editable.
const RULES: [Rule; 24] = [
    rule("work", "series", Shape::Name, Detail::Volume, true),
    rule("work", "first_published", Shape::Year, Detail::None, true),
    rule("work", "original_title", Shape::Name, Detail::None, true),
    rule("work", "original_language", Shape::Language, Detail::None, true),
    rule("work", "page_count", Shape::Pages, Detail::None, true),
    rule("work", "main_character", Shape::Name, Detail::None, false),
    rule("work", "setting_place", Shape::Name, Detail::None, false),
    rule("work", "translator", Shape::Name, Detail::Language, false),
    rule("work", "illustrator", Shape::Name, Detail::None, false),
    rule("work", "title_translation", Shape::Name, Detail::Language, false),
    rule("work", "award", Shape::Name, RESULTS, false),
    rule("work", "adaptation", Shape::Name, ADAPTATIONS, false),
    rule("author", "born", Shape::Date, Detail::None, true),
    rule("author", "birthplace", Shape::Name, Detail::None, true),
    rule("author", "died", Shape::Date, Detail::None, true),
    rule("author", "deathplace", Shape::Name, Detail::None, true),
    rule("author", "nationality", Shape::Name, Detail::None, false),
    rule("author", "occupation", Shape::Name, Detail::None, false),
    rule("author", "education", Shape::Name, Detail::None, false),
    rule("author", "writing_language", Shape::Language, Detail::None, false),
    rule("author", "movement", Shape::Name, Detail::None, false),
    rule("author", "pseudonym", Shape::Name, Detail::None, false),
    rule("author", "legal_name", Shape::Name, Detail::None, true),
    rule("author", "award", Shape::Name, RESULTS, false),
];

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub kind: String,
    pub id: u32,
    pub field: String,
    pub value: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub year: Option<i32>,
    pub source: String,
}

impl Edit {
    fn rule(&self) -> Option<&'static Rule> {
        RULES.iter().find(|rule| rule.kind == self.kind && rule.field == self.field)
    }

    pub fn is_single(&self) -> bool {
        self.rule().is_some_and(|rule| rule.single)
    }

    /// What is wrong with the form of the edit, before any page is read.
    pub fn flaw(&self) -> Option<&'static str> {
        let Some(rule) = self.rule() else { return Some("this field cannot be edited") };
        let is_value = match rule.shape {
            Shape::Name => is_name(&self.value),
            Shape::Pages => number(&self.value).is_some_and(|pages| pages <= 9999),
            Shape::Year => year_of(&self.value).is_some() && self.value.len() == 4,
            Shape::Date => date(&self.value).is_some(),
            Shape::Language => is_language(&self.value),
        };
        if !is_value {
            return Some("the value does not have the form of this field");
        }
        let is_detail = match rule.detail {
            Detail::None => self.detail.is_empty(),
            Detail::Volume => {
                self.detail.is_empty()
                    || number(&self.detail).is_some_and(|volume| volume <= 999)
            }
            Detail::Language => {
                let is_known = is_language(&self.detail);
                is_known || self.detail.is_empty() && self.field != "title_translation"
            }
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

    /// Whether the page states the value, its detail and its year.
    pub fn is_proven(&self, page: &Page) -> bool {
        let Some(rule) = self.rule() else { return false };
        let states_value = match rule.shape {
            Shape::Name | Shape::Year => page.states(&self.value),
            Shape::Pages => page.states_near(&self.value, &PAGE_WORDS),
            Shape::Language => page.states(english_name(&self.value)),
            Shape::Date => date(&self.value).is_some_and(|(year, day)| {
                page.states(year) && day.is_none_or(|day| page.states(day))
            }),
        };
        let states_volume = rule.detail != Detail::Volume
            || self.detail.is_empty()
            || page.states(&self.detail);
        let states_year = self.year.is_none_or(|year| page.states(&year.to_string()));
        states_value && states_volume && states_year
    }
}

/// A short name: no addresses, markup, invisible characters or sentences.
fn is_name(value: &str) -> bool {
    let is_visible = |character: char| {
        character.is_alphanumeric()
            || " '’.,:;!?&()-–—/\"“”„«»·・ー々".contains(character)
    };
    let lowered = value.to_lowercase();
    let is_address = ["http", "www.", "://", ".com", ".net", ".org", ".ru", ".io"]
        .iter()
        .any(|part| lowered.contains(part));
    let length = value.chars().count();
    let minimum = if has_compact_script(value) { 1 } else { 2 };
    value.trim() == value
        && !value.contains("  ")
        && (minimum..=MAX_VALUE).contains(&length)
        && value.split(' ').count() <= MAX_WORDS
        && value.chars().any(char::is_alphabetic)
        && value.chars().all(is_visible)
        && !is_address
        && !normalized(value).is_empty()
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
            year: None,
            source: String::new(),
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
            ("summary", "A very good book", ""),
            ("link", "https://example.com", ""),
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
        for kind in ["work", "author"] {
            let listed = schema["$defs"][kind]["properties"]["field"]["enum"].clone();
            let listed: Vec<String> = serde_json::from_value(listed).unwrap();
            let rules = RULES.iter().filter(|rule| rule.kind == kind);
            assert_eq!(listed, rules.map(|rule| rule.field).collect::<Vec<_>>());
        }
        let limit = &schema["properties"]["edits"]["maxItems"];
        assert_eq!(limit.as_u64(), Some(MAX_EDITS as u64));
    }
}
