use crate::books::Cursor;
use flate2::read::DeflateDecoder;
use std::{collections::HashMap, fs, io::Read, path::Path, time::SystemTime};

const MAGIC: &[u8] = b"SHLT\x01\0\0\0";

pub type Listing = Vec<(String, Option<SystemTime>)>;

/// Texts translated since the catalogue was built, from `<kind>-<language>.bin`.
#[derive(Default)]
pub struct Translations(HashMap<String, HashMap<u32, String>>);

pub fn listing(directory: &Path) -> Listing {
    let files = fs::read_dir(directory).into_iter().flatten().flatten();
    let mut found: Listing = files
        .filter_map(|file| {
            let name = file.file_name().into_string().ok()?;
            let modified = file.metadata().ok()?.modified().ok();
            Some((name.strip_suffix(".bin")?.to_string(), modified))
        })
        .collect();
    found.sort();
    found
}

impl Translations {
    pub fn read(directory: &Path, listing: &Listing) -> Translations {
        let files = listing.iter().filter_map(|(name, _)| {
            let bytes = fs::read(directory.join(format!("{name}.bin"))).ok()?;
            Some((name.clone(), texts(&bytes)?))
        });
        Translations(files.collect())
    }

    pub fn get(&self, kind: &str, code: &str, number: u32) -> Option<&str> {
        Some(self.0.get(&format!("{kind}-{code}"))?.get(&number)?)
    }
}

fn texts(file: &[u8]) -> Option<HashMap<u32, String>> {
    let mut body = Vec::new();
    DeflateDecoder::new(file.strip_prefix(MAGIC)?).read_to_end(&mut body).ok()?;
    let mut bytes = Cursor(&body);
    let mut number = 0;
    let mut texts = HashMap::new();
    while !bytes.0.is_empty() {
        number += bytes.number();
        texts.insert(number, bytes.text().to_string());
    }
    Some(texts)
}
