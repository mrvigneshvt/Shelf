use crate::catalog::SOURCE_LANGUAGES;
use crate::dumps::{Authors, Book};
use crate::segment::{deflate, put_text, put_varint};
use flate2::read::DeflateDecoder;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 4] = b"SHLT";
const VERSION: u32 = 1;

#[derive(Serialize)]
pub struct Request {
    pub work: u32,
    pub title: String,
    pub source_title: String,
    pub authors: Vec<String>,
    pub source_language: Option<&'static str>,
    pub text: String,
}

#[derive(Default)]
pub struct Translations(HashMap<u32, String>);

fn varint(bytes: &[u8], cursor: &mut usize) -> Option<u32> {
    let mut value = 0u32;
    for shift in (0..35).step_by(7) {
        let byte = *bytes.get(*cursor)?;
        *cursor += 1;
        value |= u32::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

fn records(body: &[u8]) -> HashMap<u32, String> {
    let mut translations = HashMap::new();
    let mut cursor = 0;
    let mut work = 0;
    while cursor < body.len() {
        let Some(delta) = varint(body, &mut cursor) else {
            break;
        };
        let Some(length) = varint(body, &mut cursor) else {
            break;
        };
        let Some(text) = body.get(cursor..cursor + length as usize) else {
            break;
        };
        cursor += length as usize;
        work += delta;
        let Ok(text) = str::from_utf8(text) else {
            break;
        };
        translations.insert(work, text.to_string());
    }
    translations
}

impl Translations {
    /// The texts of a file `file` wrote, `None` for anything else.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let header = bytes.get(..8)?;
        let version = u32::from_le_bytes(header[4..].try_into().ok()?);
        if !header.starts_with(MAGIC) || version != VERSION {
            return None;
        }
        let mut body = Vec::new();
        DeflateDecoder::new(&bytes[8..]).read_to_end(&mut body).ok()?;
        Some(Self(records(&body)))
    }

    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let translations = Self::parse(&bytes).unwrap_or_else(|| {
            panic!("{}: not a version {VERSION} translation file", path.display())
        });
        eprintln!("{}: {} translations", path.display(), translations.0.len());
        translations
    }

    pub fn get(&self, work: u32) -> Option<&str> {
        self.0.get(&work).map(String::as_str)
    }

    pub fn sorted(self) -> Vec<(u32, String)> {
        let mut texts: Vec<(u32, String)> = self.0.into_iter().collect();
        texts.sort_unstable();
        texts
    }
}

/// One file of the texts of all `paths`, a later file's text winning.
pub fn merged(paths: &[PathBuf]) -> Vec<u8> {
    let texts = paths.iter().flat_map(|path| Translations::load(path).0);
    file(&texts.collect())
}

/// The file `tooling/translate.py` writes: texts by ascending work or author number.
pub fn file(translations: &BTreeMap<u32, String>) -> Vec<u8> {
    let mut body = Vec::new();
    let mut previous = 0;
    for (&number, text) in translations {
        put_varint(&mut body, number - previous);
        put_text(&mut body, text);
        previous = number;
    }
    let mut bytes = MAGIC.to_vec();
    bytes.extend(VERSION.to_le_bytes());
    bytes.extend(deflate(&body, &[]));
    bytes
}

pub fn request(book: &Book, title: &str, authors: &Authors) -> Request {
    Request {
        work: book.work,
        title: title.to_string(),
        source_title: book.title.clone(),
        authors: book
            .authors
            .iter()
            .filter_map(|&id| authors.get(id))
            .map(|author| author.name.to_string())
            .collect(),
        source_language: book.description_language.map(|index| SOURCE_LANGUAGES[index]),
        text: book.description.clone(),
    }
}

/// Writes the requests in one rename, so the translator never reads half a file.
pub fn write_requests(path: &Path, requests: &[Request]) {
    let lines: String = requests
        .iter()
        .map(|request| serde_json::to_string(request).expect("request json") + "\n")
        .collect();
    let partial = path.with_extension("partial");
    std::fs::write(&partial, lines)
        .and_then(|()| std::fs::rename(&partial, path))
        .unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
    eprintln!("{}: {} requests", path.display(), requests.len());
}
