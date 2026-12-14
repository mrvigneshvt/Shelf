use super::{
    guard::{hex, random_bytes},
    page::normalized,
    rules::{
        AUTHOR, Check, DELETED, EDITION, Edit, MAX_EDITS, MERGED, NEW, OTHER, SERIES,
        WORK, is_single,
    },
};
use crate::shelf::now;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufRead, Write},
    path::Path,
};

const MAX_MERGES: usize = 8;

/// An edit in the log of what is on the pages.
#[derive(Deserialize, Serialize)]
pub struct Entry {
    pub batch: String,
    editor: String,
    added: u64,
    #[serde(flatten)]
    pub edit: Edit,
    /// Its place in the batch.
    #[serde(skip)]
    pub index: usize,
}

impl Entry {
    pub fn new(batch: &str, editor: &str, edit: Edit) -> Entry {
        let (batch, editor) = (batch.into(), editor.into());
        Entry { batch, editor, added: now(), edit, index: 0 }
    }
}

/// Edits that wait for someone with the key.
#[derive(Deserialize, Serialize)]
pub struct Suggestion {
    pub batch: String,
    pub editor: String,
    added: u64,
    #[serde(default)]
    note: String,
    pub edits: Vec<Edit>,
    checks: Vec<Check>,
    /// The places of the edits in the suggestion, as some may be decided already.
    #[serde(default)]
    pub places: Vec<usize>,
}

impl Suggestion {
    pub fn new(
        editor: String,
        note: String,
        edits: Vec<Edit>,
        checks: Vec<Check>,
    ) -> Suggestion {
        let places = (0..edits.len()).collect();
        let batch = random_hex(6);
        Suggestion { batch, editor, added: now(), note, edits, checks, places }
    }
}

pub fn random_hex(bytes: usize) -> String {
    hex(&random_bytes()[..bytes])
}

fn lines(file: &Path) -> Vec<Value> {
    let Ok(file) = File::open(file) else { return Vec::new() };
    let lines = io::BufReader::new(file).lines().map_while(Result::ok);
    lines.filter_map(|line| serde_json::from_str(&line).ok()).collect()
}

/// The entries that were not undone, as a batch or one by one.
pub fn entries(file: &Path) -> Vec<Entry> {
    let mut found: Vec<Entry> = Vec::new();
    let mut undone: HashSet<(String, Option<usize>)> = HashSet::new();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for line in lines(file) {
        if let Some(name) = line.get("undo").and_then(Value::as_str) {
            let places = line["places"].as_array().map(|places| {
                places.iter().filter_map(|at| Some(Some(at.as_u64()? as usize))).collect()
            });
            let places: Vec<Option<usize>> = places.unwrap_or_else(|| vec![None]);
            undone.extend(places.into_iter().map(|place| (name.to_string(), place)));
        } else if let Ok(mut entry) = serde_json::from_value::<Entry>(line) {
            let count = counts.entry(entry.batch.clone()).or_default();
            entry.index = *count;
            *count += 1;
            found.push(entry);
        }
    }
    found.retain(|entry| {
        let batch = |place| undone.contains(&(entry.batch.clone(), place));
        let is_editor = undone.contains(&(entry.editor.clone(), None));
        !is_editor && !batch(None) && !batch(Some(entry.index))
    });
    found
}

/// The suggestions nobody decided on yet, without the edits that are decided.
pub fn waiting(file: &Path) -> Vec<Suggestion> {
    let mut waiting: Vec<Suggestion> = Vec::new();
    let mut decided: HashMap<String, HashSet<usize>> = HashMap::new();
    for line in lines(file) {
        let Some(batch) = line.get("decided").and_then(Value::as_str) else {
            waiting.extend(serde_json::from_value::<Suggestion>(line).ok());
            continue;
        };
        let places = line["places"].as_array();
        let places: Vec<usize> = match places {
            Some(places) => {
                places.iter().filter_map(|at| Some(at.as_u64()? as usize)).collect()
            }
            None => (0..MAX_EDITS).collect(),
        };
        decided.entry(batch.to_string()).or_default().extend(places);
    }
    for suggestion in &mut waiting {
        let decided = decided.remove(&suggestion.batch).unwrap_or_default();
        let is_left = |at: &usize| !decided.contains(at);
        let edits = std::mem::take(&mut suggestion.edits).into_iter().enumerate();
        let checks = std::mem::take(&mut suggestion.checks).into_iter().enumerate();
        suggestion.places = (0..edits.len()).filter(is_left).collect();
        let edits = edits.filter(|(at, _)| is_left(at));
        suggestion.edits = edits.map(|(_, edit)| edit).collect();
        let checks = checks.filter(|(at, _)| is_left(at));
        suggestion.checks = checks.map(|(_, check)| check).collect();
    }
    waiting.retain(|suggestion| !suggestion.edits.is_empty());
    waiting
}

/// Marks edits of suggestions as decided.
pub fn decide<'a>(
    file: &Path,
    chosen: impl Iterator<Item = (&'a str, usize)>,
) -> io::Result<()> {
    mark(file, "decided", chosen)
}

/// Takes single edits off the pages. The log keeps them.
pub fn revert<'a>(
    file: &Path,
    chosen: impl Iterator<Item = (&'a str, usize)>,
) -> io::Result<usize> {
    let before = entries(file).len();
    mark(file, "undo", chosen)?;
    Ok(before - entries(file).len())
}

fn mark<'a>(
    file: &Path,
    name: &str,
    chosen: impl Iterator<Item = (&'a str, usize)>,
) -> io::Result<()> {
    let mut places: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    chosen.for_each(|(batch, at)| places.entry(batch).or_default().push(at));
    let marks = places
        .iter()
        .map(|(batch, places)| json!({ name: batch, "places": places, "added": now() }));
    let marks: Vec<Value> = marks.collect();
    if marks.is_empty() { Ok(()) } else { append(file, &marks) }
}

/// The number for the next new book. Those of undone ones are not used again.
pub fn next_number(file: &Path) -> u32 {
    let numbers = lines(file).into_iter();
    let numbers = numbers.filter(|line| line["kind"] == NEW);
    let last = numbers.filter_map(|line| line["id"].as_u64()).max();
    last.map_or(1000, |last| last as u32 + 1)
}

pub fn append(file: &Path, entries: &[impl Serialize]) -> io::Result<()> {
    let lines: Result<Vec<String>, _> =
        entries.iter().map(serde_json::to_string).collect();
    let mut file = OpenOptions::new().create(true).append(true).open(file)?;
    file.write_all((lines?.join("\n") + "\n").as_bytes())?;
    file.sync_data()
}

pub fn undo(file: &Path, name: &str) -> io::Result<usize> {
    let before = entries(file).len();
    append(file, &[json!({ "undo": name, "added": now() })])?;
    Ok(before - entries(file).len())
}

type Target = (String, u32);
/// Target, field, language and ISBN.
type Place = (Target, String, String, String);

/// What the edits together change.
#[derive(Default)]
pub struct Changes {
    added: BTreeMap<Target, Vec<Edit>>,
    /// Places and what is no longer there.
    removed: HashSet<(Place, String)>,
}

fn target(kind: &str, id: u32) -> Target {
    (kind.to_string(), id)
}

fn place(edit: &Edit) -> Place {
    let target = target(&edit.kind, edit.id);
    (target, edit.field.clone(), edit.language.clone(), edit.edition.clone())
}

impl Changes {
    pub fn read(file: &Path) -> Changes {
        Changes::of(entries(file).into_iter().map(|entry| entry.edit))
    }

    pub fn of(edits: impl Iterator<Item = Edit>) -> Changes {
        let mut changes = Changes::default();
        for edit in edits.filter(|edit| edit.field != OTHER) {
            let place = place(&edit);
            if edit.field == DELETED {
                changes.added.remove(&place.0);
                continue;
            }
            let old = normalized(&edit.old);
            let is_single = is_single(&edit.kind, &edit.field);
            let added = changes.added.entry(place.0.clone()).or_default();
            added.retain(|known| {
                let is_replaced = is_single || normalized(&known.value) == old;
                self::place(known) != place || !is_replaced
            });
            if !old.is_empty() {
                changes.removed.insert((place.clone(), old));
            }
            if !edit.value.is_empty() {
                changes.removed.remove(&(place, normalized(&edit.value)));
                added.push(edit);
            }
        }
        changes
    }

    /// The edits that add something to a book, author or series.
    pub fn about(&self, kind: &str, id: u32) -> impl Iterator<Item = &Edit> {
        let found = (!self.added.is_empty()).then(|| self.added.get(&target(kind, id)));
        found.flatten().into_iter().flatten()
    }

    pub fn all(&self, kind: &str) -> impl Iterator<Item = &Edit> {
        let kinds = target(kind, 0)..=target(kind, u32::MAX);
        self.added.range(kinds).flat_map(|(_, edits)| edits)
    }

    /// The books the catalogue does not have, the latest first.
    pub fn new_books(&self) -> impl Iterator<Item = u32> {
        let kinds = target(NEW, 0)..=target(NEW, u32::MAX);
        let books = self.added.range(kinds).rev().filter(|(_, edits)| !edits.is_empty());
        books.map(|((_, id), _)| *id)
    }

    /// Books and their place in a series, as edited.
    pub fn volumes(&self) -> impl Iterator<Item = &Edit> {
        self.all(WORK).filter(|edit| edit.field == SERIES)
    }

    /// The books that name this author since an edit.
    pub fn works_of(&self, author: u32) -> impl Iterator<Item = u32> {
        let credits = self.all(WORK).filter(|edit| edit.field == AUTHOR);
        let own = credits.filter(move |edit| edit.detail.parse() == Ok(author));
        own.map(|edit| edit.id)
    }

    /// Those that are the same as this book or author.
    pub fn duplicates_of<'a>(
        &'a self,
        kind: &'a str,
        id: u32,
    ) -> impl Iterator<Item = u32> + 'a {
        let merged = self.all(kind).filter(|edit| edit.field == MERGED);
        let merged = merged.map(|edit| edit.id);
        merged.filter(move |&other| self.merged_into(kind, other) == Some(id))
    }

    /// The book or author that stands for this one.
    pub fn merged_into(&self, kind: &str, id: u32) -> Option<u32> {
        let next = |id| self.value(kind, id, MERGED, "")?.parse::<u32>().ok();
        let mut found = next(id)?;
        for _ in 0..MAX_MERGES {
            let Some(further) = next(found) else { return Some(found) };
            found = further;
        }
        None
    }

    /// The book an edition with this ISBN was added to.
    pub fn book_of(&self, isbn: &str) -> Option<u32> {
        self.all(EDITION).find(|edit| edit.edition == isbn).map(|edit| edit.id)
    }

    fn value(&self, kind: &str, id: u32, field: &str, language: &str) -> Option<&str> {
        let mut edits = self.about(kind, id);
        let found = edits.find(|edit| edit.field == field && edit.language == language);
        found.map(|edit| edit.value.as_str())
    }

    pub fn values(&self, kind: &str, id: u32, field: &str) -> impl Iterator<Item = &str> {
        let edits = self.about(kind, id).filter(move |edit| edit.field == field);
        edits.map(|edit| edit.value.as_str())
    }

    /// The edited title, name, text or year of a place.
    pub fn text(&self, kind: &str, id: u32, field: &str, language: &str) -> Option<&str> {
        self.value(kind, id, field, language)
    }

    fn is_removed(&self, edit: &Edit) -> bool {
        self.removed.contains(&(place(edit), normalized(&edit.value)))
    }

    /// Whether a value of the catalogue was taken away, in a language or at all.
    pub fn removes(
        &self,
        kind: &str,
        id: u32,
        field: &str,
        language: &str,
        value: &str,
    ) -> bool {
        let edit = |language: &str| Edit {
            kind: kind.into(),
            id,
            field: field.into(),
            value: value.into(),
            language: language.into(),
            ..Edit::default()
        };
        !self.removed.is_empty()
            && (self.is_removed(&edit(language)) || self.is_removed(&edit("")))
    }

    pub fn has_removals(&self) -> bool {
        !self.removed.is_empty()
    }

    pub fn removes_edition(&self, id: u32, isbn: &str) -> bool {
        let edit = Edit {
            kind: EDITION.into(),
            id,
            field: "isbn".into(),
            value: isbn.into(),
            edition: isbn.into(),
            ..Edit::default()
        };
        !self.removed.is_empty() && self.is_removed(&edit)
    }

    /// The facts of the edits, then those in `file` that the edits leave.
    pub fn facts(&self, file: &Path) -> io::Result<Vec<u8>> {
        let mut facts = Vec::new();
        let edits = self.all(WORK).chain(self.all(AUTHOR));
        for edit in edits.filter(|edit| edit.field != SERIES) {
            let fact = json!({
                "kind": edit.kind,
                "id": edit.id.to_string(),
                "field": edit.field,
                "value": edit.value,
                "detail": edit.detail,
                "year": edit.year,
                "language": edit.language,
                "sources": [edit.source],
            });
            writeln!(facts, "{fact}")?;
        }
        if !file.exists() {
            return Ok(facts);
        }
        for line in fs::read(file)?.split_inclusive(|&byte| byte == b'\n') {
            if self.added.is_empty() || self.is_left(line) {
                facts.extend(line);
            }
        }
        Ok(facts)
    }

    fn is_left(&self, line: &[u8]) -> bool {
        let Ok(line) = serde_json::from_slice::<Value>(line) else { return false };
        let text = |name: &str| line[name].as_str().unwrap_or_default().to_string();
        let Ok(id) = text("id").parse() else { return false };
        let (kind, field) = (text("kind"), text("field"));
        let Some(added) = self.added.get(&target(&kind, id)) else { return true };
        let fact = Edit {
            kind,
            id,
            field,
            value: text("value"),
            language: text("language"),
            ..Edit::default()
        };
        let place = place(&fact);
        let is_filled = is_single(&fact.kind, &fact.field)
            && added.iter().any(|known| self::place(known) == place);
        !is_filled && !self.is_removed(&fact)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::rules::is_written;

    fn edit(field: &str, old: &str, value: &str) -> Edit {
        let language = if is_written("work", field) { "en" } else { "" };
        Edit {
            kind: "work".into(),
            id: 5,
            field: field.into(),
            old: old.into(),
            value: value.into(),
            language: language.into(),
            ..Edit::default()
        }
    }

    #[test]
    fn later_edits_replace_and_remove_what_was_there() {
        let directory = std::env::temp_dir().join(format!("edits-{}", random_hex(8)));
        fs::create_dir(&directory).unwrap();
        let file = directory.join("facts.jsonl");
        let fact = |id: &str, field: &str, value: &str| {
            let fact =
                json!({ "kind": "work", "id": id, "field": field, "value": value });
            format!("{fact}\n")
        };
        let crawled = fact("5", "main_character", "Mira Tolander")
            + &fact("5", "main_character", "Emil Falk")
            + &fact("5", "page_count", "90")
            + &fact("6", "page_count", "90");
        fs::write(&file, crawled).unwrap();

        let edits = [
            edit("main_character", "Mira Tolander", "Mira Tollander"),
            edit("main_character", "Emil Falk", ""),
            edit("main_character", "", "Olaf Dahl"),
            edit("main_character", "Olaf Dahl", "Olaf Dahlberg"),
            edit("page_count", "90", "318"),
            edit("title", "Harbor", "The Harbour"),
            edit("summary", "Old.", "A first text."),
            edit("summary", "A first text.", ""),
            edit("other", "", "The cover shows another book."),
        ];
        let changes = Changes::of(edits.into_iter());
        let facts = String::from_utf8(changes.facts(&file).unwrap()).unwrap();
        fs::remove_dir_all(directory).unwrap();
        let values: Vec<String> = facts
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|fact| fact["id"] == "5")
            .map(|fact| fact["value"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(values, ["Mira Tollander", "Olaf Dahlberg", "318", "The Harbour"]);
        assert_eq!(facts.matches("\"90\"").count(), 1, "another book keeps its pages");
        assert_eq!(changes.text("work", 5, "title", "en"), Some("The Harbour"));
        assert_eq!(changes.text("work", 5, "title", "de"), None);
        assert_eq!(changes.text("work", 5, "summary", "en"), None);
        assert!(changes.removes("work", 5, "summary", "en", "Old."));
        assert!(!changes.removes("work", 5, "summary", "de", "Old."));
    }

    #[test]
    fn duplicates_lead_to_the_one_that_stays() {
        let merge = |id: u32, into: &str| Edit { id, ..edit(MERGED, "", into) };
        let merges = [merge(5, "6"), merge(6, "7"), merge(8, "9"), merge(9, "8")];
        let changes = Changes::of(merges.into_iter());
        assert_eq!(changes.merged_into("work", 5), Some(7));
        assert_eq!(changes.merged_into("work", 7), None);
        assert_eq!(changes.duplicates_of("work", 7).collect::<Vec<_>>(), [5, 6]);
        assert_eq!(changes.merged_into("work", 8), None, "a circle leads nowhere");
    }
}
