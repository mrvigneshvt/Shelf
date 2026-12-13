//! Server-only sidecars beside the app packs, never listed in `manifest.segments`.
//!
//! `links-<lang>.bin` (`SHLK`) holds the ids that tie a work to other catalogues,
//! `extras-<lang>.bin` (`SHEX`) what a book page shows beyond the app pack and
//! `people-<lang>.bin` (`SHPE`) what an author page shows, keyed by author number. All
//! share one layout: magic, version, section table, `meta` section, one section per language.
//! A language section is a block index (block count, first work per block, offset table)
//! over raw deflate blocks; a block holds records sorted by work: varint work delta,
//! varint length, record bytes. Texts are varint length + UTF-8, lists varint count + items.

use crate::reader::{Blocks, Data};
use crate::segment::{
    assemble_file, deflate, indexed_blocks, meta_section, put_text, put_varint,
};
use std::ops::Range;
use std::path::Path;

pub const LINKS: &[u8; 4] = b"SHLK";
pub const EXTRAS: &[u8; 4] = b"SHEX";
pub const PEOPLE: &[u8; 4] = b"SHPE";
pub const BIOS: &[u8; 4] = b"SHBI";
pub const VERSION: u32 = 2;
pub const EDITION_CAP: usize = 300;
const NAME_BYTES: usize = 16;
const RECORDS_PER_BLOCK: usize = 16;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Links {
    pub work: u32,
    pub wikidata: u32,
    pub open_library: Vec<u32>,
    pub gutenberg: Vec<u32>,
    pub original_title: String,
    pub original_language: String,
    pub authorities: Vec<String>,
    pub author: String,
    pub series: String,
    pub position: u16,
    pub records: u32,
    pub language: String,
    pub originals: Vec<(String, u32)>,
    pub compilation: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edition {
    pub year: u16,
    pub publisher: String,
    pub isbn: String,
    pub format: u8,
    pub identifier: String,
    pub cover: u32,
    pub language: String,
    pub price: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extras {
    pub work: u32,
    pub descriptions: Vec<(String, String)>,
    pub identifiers: Vec<String>,
    pub titles: Vec<(String, String)>,
    pub translators: Vec<String>,
    pub original_title: String,
    pub editions: Vec<Edition>,
    pub contributors: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Person {
    pub number: u32,
    pub died: u16,
    pub bio: String,
    pub names: Vec<String>,
    pub identifiers: Vec<String>,
}

pub fn without_reprints(editions: &mut Vec<Edition>) {
    let reprinted = |edition: &Edition| crate::catalog::is_reprinter(&edition.publisher);
    let better = |edition: &Edition| !edition.publisher.is_empty() && !reprinted(edition);
    if !editions.iter().any(better) {
        return;
    }
    editions.retain(|edition| !reprinted(edition));
}

fn put_texts(buffer: &mut Vec<u8>, texts: &[String]) {
    put_varint(buffer, texts.len() as u32);
    texts.iter().for_each(|text| put_text(buffer, text));
}

fn put_pairs(buffer: &mut Vec<u8>, pairs: &[(String, String)]) {
    put_varint(buffer, pairs.len() as u32);
    for (key, value) in pairs {
        put_text(buffer, key);
        put_text(buffer, value);
    }
}

fn put_votes(buffer: &mut Vec<u8>, votes: &[(String, u32)]) {
    put_varint(buffer, votes.len() as u32);
    for (key, count) in votes {
        put_text(buffer, key);
        put_varint(buffer, *count);
    }
}

fn put_numbers(buffer: &mut Vec<u8>, numbers: &[u32]) {
    put_varint(buffer, numbers.len() as u32);
    numbers.iter().for_each(|&number| put_varint(buffer, number));
}

impl Links {
    pub fn encode(&self) -> Vec<u8> {
        let mut buffer = Vec::new();
        put_varint(&mut buffer, self.wikidata);
        put_numbers(&mut buffer, &self.open_library);
        put_numbers(&mut buffer, &self.gutenberg);
        put_text(&mut buffer, &self.original_title);
        put_text(&mut buffer, &self.original_language);
        put_texts(&mut buffer, &self.authorities);
        put_text(&mut buffer, &self.author);
        put_text(&mut buffer, &self.series);
        put_varint(&mut buffer, u32::from(self.position));
        put_varint(&mut buffer, self.records);
        put_text(&mut buffer, &self.language);
        put_votes(&mut buffer, &self.originals);
        buffer.push(u8::from(self.compilation));
        buffer
    }

    fn decode(work: u32, reader: &mut Cursor) -> Option<Links> {
        Some(Links {
            work,
            wikidata: reader.varint()?,
            open_library: reader.numbers()?,
            gutenberg: reader.numbers()?,
            original_title: reader.text()?,
            original_language: reader.text()?,
            authorities: reader.texts()?,
            author: reader.text()?,
            series: reader.text()?,
            position: u16::try_from(reader.varint()?).ok()?,
            records: reader.varint()?,
            language: reader.text()?,
            originals: reader.votes()?,
            compilation: reader.byte()? == 1,
        })
    }
}

impl Extras {
    pub fn encode(&self) -> Vec<u8> {
        let mut buffer = Vec::new();
        put_pairs(&mut buffer, &self.descriptions);
        put_texts(&mut buffer, &self.identifiers);
        put_pairs(&mut buffer, &self.titles);
        put_texts(&mut buffer, &self.translators);
        put_text(&mut buffer, &self.original_title);
        put_varint(&mut buffer, self.editions.len() as u32);
        for edition in &self.editions {
            put_varint(&mut buffer, u32::from(edition.year));
            put_text(&mut buffer, &edition.publisher);
            put_text(&mut buffer, &edition.isbn);
            buffer.push(edition.format);
            put_text(&mut buffer, &edition.identifier);
            put_varint(&mut buffer, edition.cover);
            put_text(&mut buffer, &edition.language);
            put_text(&mut buffer, &edition.price);
        }
        put_pairs(&mut buffer, &self.contributors);
        buffer
    }

    fn decode(work: u32, reader: &mut Cursor) -> Option<Extras> {
        let mut extras = Extras {
            work,
            descriptions: reader.pairs()?,
            identifiers: reader.texts()?,
            titles: reader.pairs()?,
            translators: reader.texts()?,
            original_title: reader.text()?,
            editions: Vec::new(),
            contributors: Vec::new(),
        };
        for _ in 0..reader.varint()? {
            extras.editions.push(Edition::decode(reader)?);
        }
        if reader.has_more() {
            extras.contributors = reader.pairs()?;
        }
        Some(extras)
    }
}

impl Edition {
    fn decode(reader: &mut Cursor) -> Option<Edition> {
        let mut edition = Edition {
            year: u16::try_from(reader.varint()?).ok()?,
            publisher: reader.text()?,
            isbn: reader.text()?,
            format: reader.byte()?,
            identifier: reader.text()?,
            ..Edition::default()
        };
        if reader.version >= 2 {
            edition.cover = reader.varint()?;
            edition.language = reader.text()?;
            edition.price = reader.text()?;
        }
        Some(edition)
    }
}

impl Person {
    pub fn encode(&self) -> Vec<u8> {
        let mut buffer = Vec::new();
        put_varint(&mut buffer, u32::from(self.died));
        put_text(&mut buffer, &self.bio);
        put_texts(&mut buffer, &self.names);
        put_texts(&mut buffer, &self.identifiers);
        buffer
    }

    fn decode(number: u32, reader: &mut Cursor) -> Option<Person> {
        Some(Person {
            number,
            died: u16::try_from(reader.varint()?).ok()?,
            bio: reader.text()?,
            names: reader.texts()?,
            identifiers: reader.texts()?,
        })
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
    version: u32,
}

impl<'a> Cursor<'a> {
    fn has_more(&self) -> bool {
        self.at < self.bytes.len()
    }

    fn byte(&mut self) -> Option<u8> {
        let byte = *self.bytes.get(self.at)?;
        self.at += 1;
        Some(byte)
    }

    fn varint(&mut self) -> Option<u32> {
        let mut value = 0u32;
        for shift in (0..35).step_by(7) {
            let byte = self.byte()?;
            value |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let slice = self.bytes.get(self.at..self.at + length)?;
        self.at += length;
        Some(slice)
    }

    fn text(&mut self) -> Option<String> {
        let length = self.varint()? as usize;
        String::from_utf8(self.take(length)?.to_vec()).ok()
    }

    fn texts(&mut self) -> Option<Vec<String>> {
        (0..self.varint()?).map(|_| self.text()).collect()
    }

    fn pairs(&mut self) -> Option<Vec<(String, String)>> {
        (0..self.varint()?).map(|_| Some((self.text()?, self.text()?))).collect()
    }

    fn votes(&mut self) -> Option<Vec<(String, u32)>> {
        (0..self.varint()?).map(|_| Some((self.text()?, self.varint()?))).collect()
    }

    fn numbers(&mut self) -> Option<Vec<u32>> {
        (0..self.varint()?).map(|_| self.varint()).collect()
    }
}

fn section(mut records: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    records.sort_by_key(|(work, _)| *work);
    records.dedup_by_key(|(work, _)| *work);
    let chunks: Vec<&[(u32, Vec<u8>)]> = records.chunks(RECORDS_PER_BLOCK).collect();
    let firsts: Vec<u32> = chunks.iter().map(|chunk| chunk[0].0).collect();
    let blocks: Vec<Vec<u8>> = chunks
        .iter()
        .map(|chunk| {
            let mut raw = Vec::new();
            let mut previous = chunk[0].0;
            for (work, bytes) in chunk.iter() {
                put_varint(&mut raw, work - previous);
                put_varint(&mut raw, bytes.len() as u32);
                raw.extend_from_slice(bytes);
                previous = *work;
            }
            deflate(&raw, &[])
        })
        .collect();
    indexed_blocks(&firsts, &blocks)
}

pub fn file(
    magic: &[u8; 4],
    month: &str,
    language: &str,
    records: Vec<(u32, Vec<u8>)>,
) -> Vec<u8> {
    let languages = vec![(language.to_string(), section(records))];
    index_file(magic, VERSION, month, languages)
}

pub fn links_file(month: &str, language: &str, links: &[Links]) -> Vec<u8> {
    let records = links.iter().map(|links| (links.work, links.encode())).collect();
    file(LINKS, month, language, records)
}

pub fn extras_file(month: &str, language: &str, extras: &[Extras]) -> Vec<u8> {
    let records = extras.iter().map(|extras| (extras.work, extras.encode())).collect();
    file(EXTRAS, month, language, records)
}

pub fn people_file(month: &str, language: &str, people: &[Person]) -> Vec<u8> {
    let records = people.iter().map(|person| (person.number, person.encode())).collect();
    file(PEOPLE, month, language, records)
}

/// One file of texts by number (translated author bios), a section per language.
pub fn texts_file(month: &str, languages: Vec<(String, Vec<(u32, String)>)>) -> Vec<u8> {
    let encoded = |texts: Vec<(u32, String)>| {
        let records = texts.into_iter().map(|(number, text)| (number, text.into_bytes()));
        section(records.collect())
    };
    let sections = languages.into_iter().map(|(code, texts)| (code, encoded(texts)));
    index_file(BIOS, VERSION, month, sections.collect())
}

fn text(_: u32, reader: &mut Cursor) -> Option<String> {
    String::from_utf8(reader.take(reader.bytes.len() - reader.at)?.to_vec()).ok()
}

pub(crate) fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes(slice.try_into().ok()?))
}

pub struct Sidecar {
    pub month: String,
    pub version: u32,
    languages: Vec<(String, Blocks)>,
    file: Data,
}

impl Sidecar {
    pub fn parse(magic: &[u8; 4], file: impl Into<Data>) -> Option<Sidecar> {
        let file = file.into();
        let version = version_of(magic, &file)?;
        let mut found = section_ranges(magic, &file)?.into_iter();
        let (_, meta) = found.next()?;
        let languages =
            found.map(|(code, range)| (code, Blocks::new(&file, range))).collect();
        Some(Sidecar { month: month_of(&file[meta])?, version, languages, file })
    }

    pub fn map(magic: &[u8; 4], path: &Path) -> Option<Sidecar> {
        Sidecar::parse(magic, Data::map(path)?)
    }

    pub fn bytes(&self) -> &[u8] {
        &self.file
    }

    pub fn codes(&self) -> impl Iterator<Item = &str> {
        self.languages.iter().map(|(code, _)| code.as_str())
    }

    /// The records of `language`, only the one of `key` when given.
    fn decoded<T>(
        &self,
        language: &str,
        key: Option<u32>,
        decode: fn(u32, &mut Cursor) -> Option<T>,
    ) -> Option<Vec<T>> {
        let (_, blocks) = self.languages.iter().find(|(code, _)| code == language)?;
        let chosen = match key.map(|key| blocks.find(key)) {
            Some(block) => block?..block? + 1,
            None => 0..blocks.firsts.len(),
        };
        let mut found = Vec::new();
        for block in chosen {
            let raw = blocks.inflated(&self.file, block, &[]);
            let mut cursor = Cursor { bytes: &raw, at: 0, version: self.version };
            let mut number = blocks.firsts[block];
            while cursor.has_more() {
                number = number.checked_add(cursor.varint()?)?;
                let length = cursor.varint()? as usize;
                let bytes = cursor.take(length)?;
                if key.is_none_or(|key| key == number) {
                    let mut record = Cursor { bytes, at: 0, version: self.version };
                    found.push(decode(number, &mut record)?);
                }
            }
        }
        Some(found)
    }

    pub fn links(&self, language: &str) -> Option<Vec<Links>> {
        self.decoded(language, None, Links::decode)
    }

    pub fn extras(&self, language: &str) -> Option<Vec<Extras>> {
        self.decoded(language, None, Extras::decode)
    }

    pub fn extras_of(&self, language: &str, work: u32) -> Option<Extras> {
        self.decoded(language, Some(work), Extras::decode)?.pop()
    }

    pub fn text_of(&self, language: &str, number: u32) -> Option<String> {
        self.decoded(language, Some(number), text)?.pop()
    }

    pub fn people(&self, language: &str) -> Option<Vec<Person>> {
        self.decoded(language, None, Person::decode)
    }

    pub fn person_of(&self, language: &str, number: u32) -> Option<Person> {
        self.decoded(language, Some(number), Person::decode)?.pop()
    }
}

/// One file with a section per language; `languages` must hold sorted records.
pub fn index_file(
    magic: &[u8; 4],
    version: u32,
    month: &str,
    languages: Vec<(String, Vec<u8>)>,
) -> Vec<u8> {
    let meta =
        meta_section(&[("format", version.to_string()), ("month", month.to_string())]);
    let mut sections = vec![("meta", meta)];
    sections.extend(languages.iter().map(|(code, bytes)| (code.as_str(), bytes.clone())));
    assemble_file(magic, version, sections)
}

fn version_of(magic: &[u8; 4], file: &[u8]) -> Option<u32> {
    let version = u32_at(file, 4)?;
    (file.get(..4)? == magic && (1..=VERSION).contains(&version)).then_some(version)
}

fn section_ranges(magic: &[u8; 4], file: &[u8]) -> Option<Vec<(String, Range<usize>)>> {
    version_of(magic, file)?;
    (0..u32_at(file, 8)? as usize)
        .map(|index| {
            let entry = 12 + index * (NAME_BYTES + 8);
            let name = file.get(entry..entry + NAME_BYTES)?;
            let name = String::from_utf8(name.to_vec()).ok()?;
            let offset = u32_at(file, entry + NAME_BYTES)? as usize;
            let length = u32_at(file, entry + NAME_BYTES + 4)? as usize;
            file.get(offset..offset + length)?;
            Some((name.trim_end_matches('\0').to_string(), offset..offset + length))
        })
        .collect()
}

/// Sections of an index file, `meta` first.
pub fn sections_of(magic: &[u8; 4], file: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    let ranges = section_ranges(magic, file)?.into_iter();
    Some(ranges.map(|(name, range)| (name, file[range].to_vec())).collect())
}

pub fn month_of(meta: &[u8]) -> Option<String> {
    String::from_utf8_lossy(meta)
        .lines()
        .find_map(|line| line.strip_prefix("month="))
        .map(str::to_string)
}

pub fn merge(magic: &[u8; 4], inputs: &[impl AsRef<Path>]) -> Result<Vec<u8>, String> {
    let mut month: Option<String> = None;
    let mut version: Option<u32> = None;
    let mut languages: Vec<(String, Vec<u8>)> = Vec::new();
    for input in inputs {
        let path = input.as_ref();
        let file = std::fs::read(path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let found = sections_of(magic, &file)
            .ok_or_else(|| format!("{}: not an index file", path.display()))?;
        let current = version_of(magic, &file).unwrap_or(VERSION);
        if *version.get_or_insert(current) != current {
            return Err(format!("{}: format {current} differs", path.display()));
        }
        for (name, bytes) in found {
            if name == "meta" {
                let current = month_of(&bytes).ok_or("missing month")?;
                if month.get_or_insert_with(|| current.clone()) != &current {
                    return Err(format!("{}: month {current} differs", path.display()));
                }
            } else if !crate::LANGUAGES.contains(&name.as_str()) {
                return Err(format!("{}: unknown language {name}", path.display()));
            } else if languages.iter().any(|(known, _)| *known == name) {
                return Err(format!("{}: language {name} repeated", path.display()));
            } else {
                languages.push((name, bytes));
            }
        }
    }
    let month = month.ok_or("no index file given")?;
    languages.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(index_file(magic, version.unwrap_or(VERSION), &month, languages))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(work: u32) -> Links {
        Links {
            work,
            wikidata: 180_736,
            open_library: vec![work, 66_554],
            gutenberg: vec![1342],
            original_title: "pride and prejudice".to_string(),
            original_language: "en".to_string(),
            authorities: vec![
                "wikidata:Q36322".to_string(),
                "viaf:102333412".to_string(),
            ],
            author: "austen jane".to_string(),
            series: String::new(),
            position: 0,
            records: 412,
            language: "en".to_string(),
            originals: vec![("pride and prejudice".to_string(), 3)],
            compilation: false,
        }
    }

    fn extras(work: u32) -> Extras {
        Extras {
            work,
            descriptions: vec![("en".to_string(), "A novel of manners.".to_string())],
            identifiers: vec![format!("ol:OL{work}W"), "pg:1342".to_string()],
            titles: vec![("ja".to_string(), "高慢と偏見".to_string())],
            translators: vec!["Karin von Schweder-Schreiner".to_string()],
            original_title: "Pride and Prejudice".to_string(),
            editions: vec![Edition {
                year: 2014,
                publisher: "Anaconda".to_string(),
                isbn: "9783730601273".to_string(),
                format: 2,
                identifier: "dnb:1051183219".to_string(),
                cover: 8_412_337,
                language: "de".to_string(),
                price: "EUR 5.95".to_string(),
            }],
            contributors: vec![("illustrator".to_string(), "Mary GrandPré".to_string())],
        }
    }

    #[test]
    fn reprints_drop_only_beside_better_editions() {
        let edition = |publisher: &str| Edition {
            publisher: publisher.to_string(),
            ..Edition::default()
        };
        let mut mixed = vec![
            edition("Creative Media Partners, LLC"),
            edition("Penguin"),
            edition(""),
            edition("Independently Published"),
        ];
        without_reprints(&mut mixed);
        assert_eq!(mixed, vec![edition("Penguin"), edition("")]);
        let mut only = vec![edition("Franklin Classics"), edition("")];
        without_reprints(&mut only);
        assert_eq!(only.len(), 2);
    }

    #[test]
    fn links_round_trip_by_work() {
        let all: Vec<Links> = (0..200).map(|index| links(10 + index * 7)).collect();
        let bytes = links_file("2026-11-05", "de", &all);
        let sidecar = Sidecar::parse(LINKS, bytes.clone()).unwrap();
        assert_eq!(sidecar.month, "2026-11-05");
        assert_eq!(sidecar.links("de").unwrap(), all);
        assert_eq!(sidecar.extras_of("de", 10 + 150 * 7), None);
        assert!(Sidecar::parse(EXTRAS, bytes).is_none());
    }

    #[test]
    fn extras_merge_and_round_trip() {
        let directory =
            std::env::temp_dir().join(format!("sidecar-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let german = vec![extras(4), extras(9)];
        let japanese = vec![extras(4)];
        let de = directory.join("extras-de.bin");
        let ja = directory.join("extras-ja.bin");
        std::fs::write(&de, extras_file("2026-11-05", "de", &german)).unwrap();
        std::fs::write(&ja, extras_file("2026-11-05", "ja", &japanese)).unwrap();
        let merged = merge(EXTRAS, &[ja, de]).unwrap();
        let sidecar = Sidecar::parse(EXTRAS, merged).unwrap();
        assert_eq!(sidecar.extras("de").unwrap(), german);
        assert_eq!(sidecar.extras_of("ja", 4), Some(japanese[0].clone()));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn extras_without_contributors_still_read() {
        let mut old = extras(4);
        old.contributors.clear();
        let mut record = old.encode();
        record.pop();
        let decoded =
            Extras::decode(4, &mut Cursor { bytes: &record, at: 0, version: VERSION });
        assert_eq!(decoded, Some(old));
    }

    #[test]
    fn first_format_editions_still_read() {
        let mut old = extras(4);
        let edition = &mut old.editions[0];
        edition.cover = 0;
        edition.language.clear();
        edition.price.clear();
        old.contributors.clear();
        let mut record = old.encode();
        record.truncate(record.len() - 4);
        let decoded =
            Extras::decode(4, &mut Cursor { bytes: &record, at: 0, version: 1 });
        assert_eq!(decoded, Some(old));
    }

    #[test]
    fn merge_keeps_the_format_of_its_inputs() {
        let name = format!("sidecar-old-{}", std::process::id());
        let directory = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("extras-de.bin");
        let section = section(Vec::new());
        let old = index_file(EXTRAS, 1, "2026-11-05", vec![("de".to_string(), section)]);
        std::fs::write(&path, old).unwrap();
        let merged = merge(EXTRAS, &[&path]).unwrap();
        assert_eq!(Sidecar::parse(EXTRAS, merged).unwrap().version, 1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn people_round_trip_by_number() {
        let person = Person {
            number: 23_919,
            died: 0,
            bio: "British author.".to_string(),
            names: vec!["Joanne Rowling".to_string()],
            identifiers: vec![
                "viaf:116796842".to_string(),
                "wikidata:Q34660".to_string(),
            ],
        };
        let bytes = people_file("2026-11-05", "en", std::slice::from_ref(&person));
        let sidecar = Sidecar::parse(PEOPLE, bytes).unwrap();
        assert_eq!(sidecar.person_of("en", 23_919), Some(person));
        assert_eq!(sidecar.person_of("en", 1), None);
    }
}
