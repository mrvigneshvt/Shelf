use super::{
    guard::{hex, random_bytes},
    rules::Edit,
};
use crate::shelf::now;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io::{self, BufRead, Write},
    path::Path,
};

/// A fact in the log, which is only ever added to.
#[derive(Deserialize, Serialize)]
pub struct Entry {
    batch: String,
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

pub fn random_hex(bytes: usize) -> String {
    hex(&random_bytes()[..bytes])
}

/// The entries that were not undone.
pub fn entries(file: &Path) -> Vec<Entry> {
    let Ok(file) = File::open(file) else { return Vec::new() };
    let lines = io::BufReader::new(file).lines().map_while(Result::ok);
    let lines = lines.filter_map(|line| serde_json::from_str::<Value>(&line).ok());
    let (undone, added): (Vec<Value>, Vec<Value>) =
        lines.partition(|line| line.get("undo").is_some());
    let undone: HashSet<&str> =
        undone.iter().filter_map(|line| line["undo"].as_str()).collect();
    let added = added.into_iter().filter_map(|line| serde_json::from_value(line).ok());
    let is_kept = |entry: &Entry| {
        !undone.contains(entry.batch.as_str()) && !undone.contains(entry.editor.as_str())
    };
    added.filter(is_kept).collect()
}

/// The facts of the log in the format of `facts.jsonl`.
pub fn facts(file: &Path) -> Vec<u8> {
    let lines = entries(file).into_iter().map(|Entry { edit, .. }| {
        let fact = json!({
            "kind": edit.kind,
            "id": edit.id.to_string(),
            "field": edit.field,
            "value": edit.value,
            "detail": edit.detail,
            "year": edit.year,
            "sources": [edit.source],
        });
        format!("{fact}\n")
    });
    lines.collect::<String>().into_bytes()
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
