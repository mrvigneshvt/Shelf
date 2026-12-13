use super::{
    guard::{hex, random_bytes},
    page::normalized,
    rules::{Check, Edit, NEW, OTHER, is_single, is_written},
};
use crate::shelf::now;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufRead, Write},
    path::Path,
};

/// An edit in the log of what is on the pages.
#[derive(Deserialize, Serialize)]
pub struct Entry {
    pub batch: String,
    editor: String,
    added: u64,
    #[serde(flatten)]
    pub edit: Edit,
}

impl Entry {
    pub fn new(batch: &str, editor: &str, edit: Edit) -> Entry {
        Entry { batch: batch.into(), editor: editor.into(), added: now(), edit }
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
}

impl Suggestion {
    pub fn new(
        editor: String,
        note: String,
        edits: Vec<Edit>,
        checks: Vec<Check>,
    ) -> Suggestion {
        Suggestion { batch: random_hex(6), editor, added: now(), note, edits, checks }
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

/// The names under `key` and the other lines.
fn without(lines: Vec<Value>, key: &str) -> (HashSet<String>, Vec<Value>) {
    let (marks, others): (Vec<Value>, Vec<Value>) =
        lines.into_iter().partition(|line| line.get(key).is_some());
    let names = marks.iter().filter_map(|mark| mark[key].as_str());
    (names.map(str::to_string).collect(), others)
}

/// The entries that were not undone.
pub fn entries(file: &Path) -> Vec<Entry> {
    let (undone, added) = without(lines(file), "undo");
    let added = added.into_iter().filter_map(|line| serde_json::from_value(line).ok());
    let is_kept =
        |entry: &Entry| !undone.contains(&entry.batch) && !undone.contains(&entry.editor);
    added.filter(is_kept).collect()
}

/// The suggestions nobody decided on yet.
pub fn waiting(file: &Path) -> Vec<Suggestion> {
    let (decided, added) = without(lines(file), "decided");
    let added = added.into_iter().filter_map(|line| serde_json::from_value(line).ok());
    added.filter(|found: &Suggestion| !decided.contains(&found.batch)).collect()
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

type Place = (String, u32, String, String);

/// What the edits together change.
#[derive(Default)]
pub struct Changes {
    added: Vec<Edit>,
    /// Places and what is no longer there.
    removed: HashSet<(Place, String)>,
    texts: HashMap<Place, String>,
    targets: HashSet<(String, u32)>,
}

fn place(edit: &Edit) -> Place {
    (edit.kind.clone(), edit.id, edit.field.clone(), edit.language.clone())
}

impl Changes {
    pub fn read(file: &Path) -> Changes {
        Changes::of(entries(file).into_iter().map(|entry| entry.edit))
    }

    pub fn of(edits: impl Iterator<Item = Edit>) -> Changes {
        let mut changes = Changes::default();
        for edit in edits.filter(|edit| edit.field != OTHER) {
            let place = place(&edit);
            let old = normalized(&edit.old);
            let is_single = is_single(&edit.kind, &edit.field);
            changes.added.retain(|known| {
                let is_replaced = is_single || normalized(&known.value) == old;
                self::place(known) != place || !is_replaced
            });
            changes.targets.insert((edit.kind.clone(), edit.id));
            if !old.is_empty() {
                changes.removed.insert((place.clone(), old));
            }
            changes.removed.remove(&(place.clone(), normalized(&edit.value)));
            if edit.value.is_empty() {
                changes.texts.remove(&place);
                continue;
            }
            let is_shown = ["first_published", "photo"].contains(&edit.field.as_str());
            if is_shown || is_written(&edit.kind, &edit.field) {
                changes.texts.insert(place, edit.value.clone());
            }
            changes.added.push(edit);
        }
        changes
    }

    /// The edits that add something to a book or author.
    pub fn about(&self, kind: &str, id: u32) -> impl Iterator<Item = &Edit> {
        self.added.iter().filter(move |edit| edit.id == id && edit.kind == kind)
    }

    /// The books the catalogue does not have, the latest first.
    pub fn new_books(&self) -> impl Iterator<Item = u32> {
        let titles = self.added.iter().rev();
        titles
            .filter(|edit| edit.kind == NEW && edit.field == "title")
            .map(|edit| edit.id)
    }

    /// Books and their place in a series, as edited.
    pub fn volumes(&self) -> impl Iterator<Item = &Edit> {
        self.added.iter().filter(|edit| edit.kind == "work" && edit.field == "series")
    }

    /// Whether the book was taken out of the series the catalogue has it in.
    pub fn leaves_series(&self, id: u32, name: &str) -> bool {
        let edit = Edit {
            kind: "work".into(),
            id,
            field: "series".into(),
            value: name.into(),
            ..Edit::default()
        };
        self.is_removed(&edit)
    }

    /// The edited title, name, text or year of a place.
    pub fn text(&self, kind: &str, id: u32, field: &str, language: &str) -> Option<&str> {
        if self.texts.is_empty() {
            return None;
        }
        let place = (kind.to_string(), id, field.to_string(), language.to_string());
        self.texts.get(&place).map(String::as_str)
    }

    /// Whether a text of the catalogue was removed without a better one.
    pub fn is_removed(&self, edit: &Edit) -> bool {
        self.removed.contains(&(place(edit), normalized(&edit.value)))
    }

    pub fn is_text_removed(
        &self,
        kind: &str,
        id: u32,
        field: &str,
        language: &str,
        text: &str,
    ) -> bool {
        let edit = Edit {
            kind: kind.into(),
            id,
            field: field.into(),
            value: text.into(),
            language: language.into(),
            ..Edit::default()
        };
        !self.removed.is_empty() && self.is_removed(&edit)
    }

    /// The facts of the edits, then those in `file` that the edits leave.
    pub fn facts(&self, file: &Path) -> io::Result<Vec<u8>> {
        let mut facts = Vec::new();
        for edit in self.added.iter().filter(|edit| edit.kind != NEW) {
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
            if self.targets.is_empty() || self.is_left(line) {
                facts.extend(line);
            }
        }
        Ok(facts)
    }

    fn is_left(&self, line: &[u8]) -> bool {
        let Ok(line) = serde_json::from_slice::<Value>(line) else { return false };
        let text = |name: &str| line[name].as_str().unwrap_or_default().to_string();
        let Ok(id) = text("id").parse() else { return false };
        let target = (text("kind"), id);
        if !self.targets.contains(&target) {
            return true;
        }
        let fact = Edit {
            kind: target.0,
            id,
            field: text("field"),
            value: text("value"),
            language: text("language"),
            ..Edit::default()
        };
        let place = place(&fact);
        let is_filled = is_single(&fact.kind, &fact.field)
            && self.added.iter().any(|known| self::place(known) == place);
        !is_filled && !self.is_removed(&fact)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(changes.is_removed(&edit("summary", "", "Old.")));
    }
}
