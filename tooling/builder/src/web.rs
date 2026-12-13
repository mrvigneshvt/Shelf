//! The website stage: opens a finished release, lists what to translate for the site and
//! writes `books.bin` in parts.

use crate::LANGUAGES;
use crate::books::{ALIGNMENT, MAGIC, Sections, VERSION, sections};
use crate::catalog::{SOURCE_LANGUAGES, detect_language};
use crate::reader::{
    Catalogue, Ranks, Segment, Tag, WEB_RANKS, current_segments, is_web, parse_name,
};
use crate::sidecar::{EXTRAS, PEOPLE, Person, Sidecar};
use crate::translations::{Request, Translations, write_requests};
use crate::works::Works;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Cloudflare Pages takes files up to 25 MiB; parts must be whole memory pages.
pub const PART_BYTES: usize = 25 << 20;
const NAME_BYTES: usize = 24;
const ENTRY_BYTES: usize = NAME_BYTES + 16;
const FORM_WEIGHT: f64 = 0.25;
const TITLE_REQUESTS: usize = 5000;
const USAGE: &str = "usage: builder web <release dir> <output dir> [--bios <dir>]";

#[derive(Clone, Copy)]
struct AuthorEntry {
    number: u32,
    language: u16,
    segment: u16,
    slot: u32,
}

/// A finished release.
pub struct Site {
    pub month: String,
    pub catalogues: Vec<Catalogue>,
    pub works: Works,
    pub extras: Option<Sidecar>,
    pub people: Option<Sidecar>,
    authors: Vec<AuthorEntry>,
}

/// A work a language could show under a translated title: its unified number, the
/// catalogue holding it and its number and score there.
struct Untitled {
    unified: u32,
    source: usize,
    work: u32,
    score: f64,
}

fn parallel<T: Sync, R: Send>(
    items: &[T],
    task: impl Fn(usize, &T) -> R + Sync,
) -> Vec<R> {
    let indexed: Vec<(usize, &T)> = items.iter().enumerate().collect();
    crate::parallel::run(&indexed, items.len(), |&(index, item)| task(index, item))
}

fn author_entries(language: usize, catalogue: &Catalogue) -> Vec<AuthorEntry> {
    let segments = catalogue.segments.iter().enumerate();
    segments
        .flat_map(|(segment, source)| {
            (0..source.author_count as u32).map(move |slot| AuthorEntry {
                number: source.author(slot).number,
                language: language as u16,
                segment: segment as u16,
                slot,
            })
        })
        .collect()
}

/// The tags of a catalogue with their rarity, broad form and audience tags at a quarter.
pub fn tag_weights(catalogue: &Catalogue) -> Vec<(&Tag, f64)> {
    let listed = catalogue.segments.iter().map(|segment| &segment.tags);
    let Some(tags) = listed.max_by_key(|tags| tags.len()) else {
        return Vec::new();
    };
    let works = f64::from(catalogue.work_count());
    let weighed = tags.iter().map(|tag| {
        let counts = catalogue.segments.iter().map(|segment| segment.tag_count(tag.id));
        let count = counts.sum::<u32>();
        let rarity = (1.0 + works / f64::from(count.max(1))).ln();
        let is_broad = ["form", "audience"].contains(&tag.category.as_str());
        (tag, if is_broad { rarity * FORM_WEIGHT } else { rarity })
    });
    weighed.collect()
}

pub fn bio_language(bio: &str) -> Option<&'static str> {
    detect_language(bio).map(|index| SOURCE_LANGUAGES[index])
}

fn read_manifest(directory: &Path) -> Result<serde_json::Value, String> {
    let path = directory.join("manifest.json");
    let bytes =
        std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|error| format!("manifest: {error}"))
}

/// `(language, pack, id)` of every manifest entry.
pub fn manifest_entries(manifest: &serde_json::Value) -> Vec<(String, String, String)> {
    let entries = manifest["segments"].as_array().into_iter().flatten();
    entries
        .filter_map(|entry| {
            let text = |name: &str| entry[name].as_str().map(str::to_string);
            Some((text("language")?, text("pack")?, text("id")?))
        })
        .collect()
}

/// The files of a release that only the website reads, like `manifest_entries`.
fn web_entries(directory: &Path) -> Vec<(String, String, String)> {
    let files = std::fs::read_dir(directory).into_iter().flatten().flatten();
    let names = files.map(|file| file.file_name().to_string_lossy().into_owned());
    let mut entries: Vec<(String, String, String)> = names
        .filter(|name| is_web(name))
        .filter_map(|name| {
            let (language, pack, _) = parse_name(&name)?;
            let id = name.trim_end_matches(".bin").to_string();
            Some((language.to_string(), pack.to_string(), id))
        })
        .collect();
    entries.sort_unstable();
    entries
}

fn open_catalogue(
    directory: &Path,
    code: &str,
    entries: &[(String, String, String)],
) -> Result<Catalogue, String> {
    let mut segments = Vec::new();
    let mut ranks = None;
    for (_, pack, id) in entries.iter().filter(|(language, ..)| language == code) {
        let path = directory.join(format!("{id}.bin"));
        let broken = || format!("{} is not a segment", path.display());
        match pack.as_str() {
            "ranks" | WEB_RANKS => ranks = Some(Ranks::map(&path).ok_or_else(broken)?),
            _ => segments.push(Segment::map(&path).ok_or_else(broken)?),
        }
    }
    Ok(Catalogue::new(code, current_segments(segments), ranks))
}

/// An author's alias numbers by the number their pages use.
pub fn author_groups(works: &Works) -> HashMap<u32, Vec<u32>> {
    let mut groups: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(alias, author) in &works.authors {
        groups.entry(author).or_default().push(alias);
    }
    groups
}

/// One person out of an author's records, in catalogue then number order.
pub fn merged(records: impl Iterator<Item = Person>) -> Person {
    let mut person = Person::default();
    for found in records {
        person.died = person.died.max(found.died);
        if person.bio.is_empty() {
            person.bio = found.bio;
        }
        for name in found.names {
            if !person.names.contains(&name) {
                person.names.push(name);
            }
        }
        person.identifiers.extend(found.identifiers);
    }
    person.identifiers.sort();
    person.identifiers.dedup();
    person
}

struct Credit {
    language: usize,
    name: String,
    score: f64,
}

/// An author with a bio: its language when that can be told, their other names, the
/// catalogues crediting them and their name and summed work scores there.
struct Profile {
    bio: String,
    language: Option<&'static str>,
    names: Vec<String>,
    credits: Vec<Credit>,
}

impl Profile {
    fn new(person: &Person) -> Profile {
        Profile {
            bio: person.bio.clone(),
            language: bio_language(&person.bio),
            names: person.names.clone(),
            credits: Vec::new(),
        }
    }

    /// The credit in catalogue `language` and the language to translate the bio from,
    /// when the author is credited there and the bio is in another language.
    fn foreign(
        &self,
        language: usize,
        codes: &[&str],
    ) -> Option<(&Credit, &'static str)> {
        let credit = self.credits.iter().find(|credit| credit.language == language)?;
        let source = self.language.filter(|&source| source != codes[language])?;
        Some((credit, source))
    }

    fn request(&self, author: u32, language: usize, codes: &[&str]) -> Option<Request> {
        let (credit, source) = self.foreign(language, codes)?;
        let named = self.credits.iter().find(|known| codes[known.language] == source);
        let first = self.credits.first()?;
        let names = std::iter::once(&first.name).chain(&self.names);
        Some(Request {
            work: author,
            title: credit.name.clone(),
            source_title: named.unwrap_or(first).name.clone(),
            authors: names.cloned().collect(),
            source_language: Some(source),
            text: self.bio.clone(),
        })
    }
}

impl Site {
    /// Opens the layout `publish` uploads: manifest.json, the segments it lists,
    /// works.bin, extras.bin and people.bin.
    pub fn from_release(directory: &Path) -> Result<Site, String> {
        let manifest = read_manifest(directory)?;
        let month = manifest["month"].as_str().ok_or("manifest without month")?;
        let mut entries = manifest_entries(&manifest);
        entries.extend(web_entries(directory));
        let listed = |code: &&str| entries.iter().any(|(language, ..)| language == code);
        let codes: Vec<&str> = LANGUAGES.into_iter().filter(listed).collect();
        let opened =
            parallel(&codes, |_, code| open_catalogue(directory, code, &entries));
        let catalogues = opened.into_iter().collect::<Result<Vec<_>, String>>()?;
        let sidecar = |name: &str, magic| Sidecar::map(magic, &directory.join(name));
        let mut authors = parallel(&catalogues, author_entries).concat();
        authors.sort_unstable_by_key(|entry| (entry.number, entry.language));
        Ok(Site {
            month: month.to_string(),
            authors,
            catalogues,
            works: Works::load(&directory.join("works.bin")).unwrap_or_default(),
            extras: sidecar("extras.bin", EXTRAS),
            people: sidecar("people.bin", PEOPLE),
        })
    }

    fn codes(&self) -> Vec<&str> {
        self.catalogues.iter().map(|catalogue| catalogue.language.as_str()).collect()
    }

    /// Every author's merged person by the number their pages use.
    pub fn people(&self) -> BTreeMap<u32, Person> {
        let Some(people) = &self.people else {
            return BTreeMap::new();
        };
        let records = |code: &str| -> HashMap<u32, Person> {
            let found = people.people(code).unwrap_or_default().into_iter();
            found.map(|person| (person.number, person)).collect()
        };
        let found: Vec<HashMap<u32, Person>> = people.codes().map(records).collect();
        let aliases: HashMap<u32, u32> = self.works.authors.iter().copied().collect();
        let groups = author_groups(&self.works);
        let credited = found.iter().flat_map(|records| records.keys());
        let authors: BTreeSet<u32> =
            credited.map(|number| *aliases.get(number).unwrap_or(number)).collect();
        let person = |author: u32| {
            let numbers: Vec<u32> = std::iter::once(author)
                .chain(groups.get(&author).into_iter().flatten().copied())
                .collect();
            let records = found.iter().flat_map(|records| {
                numbers.iter().filter_map(|number| records.get(number).cloned())
            });
            Person { number: author, ..merged(records) }
        };
        authors.into_iter().map(|author| (author, person(author))).collect()
    }

    /// Authors with a bio: per crediting catalogue their name and summed work scores.
    fn profiles(&self, people: &BTreeMap<u32, Person>) -> BTreeMap<u32, Profile> {
        let aliases: HashMap<u32, u32> = self.works.authors.iter().copied().collect();
        let mut profiles: BTreeMap<u32, Profile> = BTreeMap::new();
        for entry in &self.authors {
            let author = *aliases.get(&entry.number).unwrap_or(&entry.number);
            let Some(person) =
                people.get(&author).filter(|person| !person.bio.is_empty())
            else {
                continue;
            };
            let (language, segment) = (entry.language as usize, entry.segment as usize);
            let catalogue = &self.catalogues[language];
            let record = catalogue.segments[segment].author(entry.slot);
            let works = catalogue.visible_works(segment, &record.works);
            let score: f64 = works.iter().map(|&work| catalogue.score(work)).sum();
            let profile = profiles.entry(author).or_insert_with(|| Profile::new(person));
            match profile.credits.iter_mut().find(|credit| credit.language == language) {
                Some(credit) => credit.score += score,
                None => {
                    profile.credits.push(Credit { language, name: record.name, score })
                }
            }
        }
        for profile in profiles.values_mut() {
            profile.credits.sort_by_key(|credit| credit.language);
        }
        profiles
    }

    /// Per language the bios to translate, most read authors first: authors credited
    /// there whose bio is in another language and not among the `previous` results.
    pub fn bio_requests(&self, previous: Option<&Path>) -> Vec<(String, Vec<Request>)> {
        let codes = self.codes();
        let profiles = self.profiles(&self.people());
        parallel(&codes, |language, code| {
            let stored = previous
                .map(|directory| texts_in(directory, "bios", code))
                .unwrap_or_default();
            let mut wanted: Vec<(f64, Request)> = profiles
                .iter()
                .filter(|(author, _)| stored.get(**author).is_none())
                .filter_map(|(&author, profile)| {
                    let (credit, _) = profile.foreign(language, &codes)?;
                    Some((credit.score, profile.request(author, language, &codes)?))
                })
                .collect();
            wanted.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.work.cmp(&b.1.work)));
            let requests = wanted.into_iter().map(|(_, request)| request).collect();
            (code.to_string(), requests)
        })
    }

    /// Per author the works their pages show, by crediting catalogue.
    fn shelves(&self) -> HashMap<u32, Vec<(usize, Vec<u32>)>> {
        let aliases: HashMap<u32, u32> = self.works.authors.iter().copied().collect();
        let mut shelves: HashMap<u32, Vec<(usize, Vec<u32>)>> = HashMap::new();
        for entry in &self.authors {
            let author = *aliases.get(&entry.number).unwrap_or(&entry.number);
            let (language, segment) = (entry.language as usize, entry.segment as usize);
            let catalogue = &self.catalogues[language];
            let record = catalogue.segments[segment].author(entry.slot);
            let works = catalogue.visible_works(segment, &record.works);
            shelves.entry(author).or_default().push((language, works));
        }
        shelves
    }

    /// Whether the Wikidata labels of `untitled` name it in `code`.
    fn labelled(&self, untitled: &Untitled, code: &str) -> bool {
        let source = &self.catalogues[untitled.source].language;
        let extras = self
            .extras
            .as_ref()
            .and_then(|extras| extras.extras_of(source, untitled.work));
        extras.is_some_and(|extras| extras.titles.iter().any(|(known, _)| known == code))
    }

    fn title_request(&self, untitled: &Untitled) -> Option<Request> {
        let catalogue = &self.catalogues[untitled.source];
        let book = catalogue.book(untitled.work)?;
        let source = SOURCE_LANGUAGES.iter().find(|&&code| code == catalogue.language);
        Some(Request {
            work: untitled.unified,
            title: String::new(),
            source_title: String::new(),
            authors: book.authors.into_iter().map(|author| author.name).collect(),
            source_language: source.copied(),
            text: book.title,
        })
    }

    /// Per language the titles to translate, most read first: works on the pages of
    /// authors credited there that the language holds no edition, Wikidata label or
    /// `previous` translation of, by unified work number.
    pub fn title_requests(&self, previous: Option<&Path>) -> Vec<(String, Vec<Request>)> {
        let codes = self.codes();
        let unified = self.works.unified_ids();
        let unified_of = |work: u32| *unified.get(&work).unwrap_or(&work);
        let catalogues = self.catalogues.iter().enumerate();
        let held: HashSet<(u32, usize)> = catalogues
            .flat_map(|(language, catalogue)| {
                catalogue.works().iter().map(move |&work| (unified_of(work), language))
            })
            .collect();
        let shelves = self.shelves();
        parallel(&codes, |language, code| {
            let stored = previous.map(|directory| texts_in(directory, "titles", code));
            let stored = stored.unwrap_or_default();
            let credited = shelves
                .values()
                .filter(|shelf| shelf.iter().any(|(credited, _)| *credited == language));
            let shelved = credited.flatten().filter(|(source, _)| *source != language);
            let mut wanted: Vec<Untitled> = shelved
                .flat_map(|(source, works)| {
                    works.iter().map(|&work| Untitled {
                        unified: unified_of(work),
                        source: *source,
                        work,
                        score: self.catalogues[*source].score(work),
                    })
                })
                .filter(|untitled| !held.contains(&(untitled.unified, language)))
                .filter(|untitled| stored.get(untitled.unified).is_none())
                .collect();
            wanted.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.work.cmp(&b.work)));
            let mut seen = HashSet::new();
            wanted.retain(|untitled| seen.insert(untitled.unified));
            let requests = wanted
                .iter()
                .filter(|untitled| !self.labelled(untitled, code))
                .filter_map(|untitled| self.title_request(untitled))
                .take(TITLE_REQUESTS)
                .collect();
            (code.to_string(), requests)
        })
    }

    /// Per language the machine-translated titles stored in `directory`.
    pub fn translated_titles(
        &self,
        directory: &Path,
    ) -> Vec<(String, Vec<(u32, String)>)> {
        let codes = self.codes();
        let stored = codes.iter().map(|code| (code, texts_in(directory, "titles", code)));
        stored.map(|(code, titles)| (code.to_string(), titles.sorted())).collect()
    }

    /// Per language the translations in `directory` of bios still written in another
    /// language, for authors credited there, by author number.
    pub fn bios_in(&self, directory: &Path) -> Vec<(String, Vec<(u32, String)>)> {
        let codes = self.codes();
        let profiles = self.profiles(&self.people());
        parallel(&codes, |language, code| {
            let stored = texts_in(directory, "bios", code);
            let fits =
                |text: &&str| bio_language(text).is_none_or(|found| found == *code);
            let translated = profiles.iter().filter_map(|(&author, profile)| {
                profile.foreign(language, &codes)?;
                Some((author, stored.get(author).filter(fits)?.to_string()))
            });
            (code.to_string(), translated.collect())
        })
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn padding(length: usize) -> usize {
    length.next_multiple_of(ALIGNMENT) - length
}

fn header(sections: &Sections) -> Vec<u8> {
    let mut header = MAGIC.to_vec();
    header.extend(VERSION.to_le_bytes());
    header.extend((sections.len() as u32).to_le_bytes());
    let mut offset = 12 + sections.len() * ENTRY_BYTES;
    offset += padding(offset);
    for (name, bytes) in sections {
        let mut padded = [0u8; NAME_BYTES];
        padded[..name.len()].copy_from_slice(name.as_bytes());
        header.extend(padded);
        header.extend((offset as u64).to_le_bytes());
        header.extend((bytes.len() as u64).to_le_bytes());
        offset += bytes.len() + padding(bytes.len());
    }
    header
}

fn texts_in(directory: &Path, kind: &str, code: &str) -> Translations {
    Translations::load(&directory.join(format!("{kind}-{code}.bin")))
}

/// A file written as `<name>.000`, `<name>.001`, … of `part_bytes` each.
struct Parts {
    directory: PathBuf,
    part_bytes: usize,
    names: Vec<String>,
    current: Option<std::fs::File>,
    size: usize,
    digest: Sha256,
}

impl Parts {
    fn write(&mut self, mut bytes: &[u8]) -> std::io::Result<()> {
        while !bytes.is_empty() {
            let filled = self.size % self.part_bytes;
            if filled == 0 {
                let name = format!("books.bin.{:03}", self.names.len());
                self.current = Some(std::fs::File::create(self.directory.join(&name))?);
                self.names.push(name);
            }
            let (now, rest) = bytes.split_at(bytes.len().min(self.part_bytes - filled));
            self.current.as_mut().expect("open part").write_all(now)?;
            self.digest.update(now);
            self.size += now.len();
            bytes = rest;
        }
        Ok(())
    }
}

fn write(
    sections: &Sections,
    month: &str,
    directory: &Path,
    part_bytes: usize,
) -> std::io::Result<()> {
    let mut parts = Parts {
        directory: directory.to_path_buf(),
        part_bytes,
        names: Vec::new(),
        current: None,
        size: 0,
        digest: Sha256::new(),
    };
    let header = header(sections);
    for bytes in std::iter::once(&header).chain(sections.iter().map(|(_, bytes)| bytes)) {
        parts.write(bytes)?;
        parts.write(&[0; ALIGNMENT][..padding(bytes.len())])?;
    }
    let index = serde_json::json!({
        "format": VERSION,
        "release": month,
        "size": parts.size,
        "sha256": hex(&parts.digest.finalize()),
        "parts": parts.names,
    });
    let text = serde_json::to_string_pretty(&index).expect("index json") + "\n";
    std::fs::write(directory.join("books.json"), text)
}

/// Writes the website database of a finished release directory to `output`, and last its
/// `books.json`, with the translations made so far in `translated`.
pub fn build(release: &Path, output: &Path, translated: &Path) -> Result<(), String> {
    let site = Site::from_release(release)?;
    let sections = sections(&site, translated);
    for (name, bytes) in &sections {
        eprintln!("{name}: {} bytes", bytes.len());
    }
    write(&sections, &site.month, output, PART_BYTES)
        .map_err(|error| format!("{}: {error}", output.display()))
}

/// Writes `bios-<language>.jsonl` and `titles-<language>.jsonl` for `translate.py`,
/// leaving out what `previous` (`bios-` and `titles-<language>.bin`) already holds.
pub fn requests(
    release: &Path,
    output: &Path,
    previous: Option<&Path>,
) -> Result<(), String> {
    let site = Site::from_release(release)?;
    std::fs::create_dir_all(output)
        .map_err(|error| format!("{}: {error}", output.display()))?;
    for (code, requests) in site.bio_requests(previous) {
        write_requests(&output.join(format!("bios-{code}.jsonl")), &requests);
    }
    for (code, requests) in site.title_requests(previous) {
        write_requests(&output.join(format!("titles-{code}.jsonl")), &requests);
    }
    Ok(())
}

/// `builder web <release dir> <output file> [--bios <dir>]`.
pub fn command(arguments: &[String]) {
    let texts: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let path = Path::new;
    let done = match texts[..] {
        [release, output] => build(path(release), path(output), path(release)),
        [release, output, "--bios", bios] => {
            build(path(release), path(output), path(bios))
        }
        _ => Err(USAGE.to_string()),
    };
    done.unwrap_or_else(|error| panic!("{error}"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dumps::Authors;
    use crate::reader::WEB;
    use crate::release::{Published, merged_manifest, write_manifest};
    use crate::segment::{self, Meta, Popularity, Work};
    use crate::sidecar::{Extras, extras_file, people_file};
    use crate::translations;
    use std::path::PathBuf;

    const MONTH: &str = "2026-11-05";
    const ROWLING: u32 = 100;
    const HERBERT: u32 = 101;
    const ENDE: u32 = 102;
    const ROWLING_TWIN: u32 = 103;
    const ENGLISH_BIO: &str = "She is the author of the books and was born in the west.";
    const GERMAN_BIO: &str =
        "Er ist der Autor der Bücher und wurde in der Stadt geboren.";
    const TRANSLATED: &str =
        "Sie ist die Autorin der Bücher und wurde im Westen geboren.";

    fn scratch(name: &str) -> PathBuf {
        let name = format!("shelf-web-{}-{name}", std::process::id());
        let directory = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn work<'a>(id: u32, title: &'a str, authors: &'a [u32]) -> Work<'a> {
        Work {
            id,
            title,
            subtitle: "",
            alternate: "",
            authors,
            year: 0,
            cover: 0,
            tags: &[1, 2],
            themes: &[],
            series: None,
            description: "",
            translated: false,
            isbns: &[7],
            library_cover: None,
        }
    }

    fn write_language(directory: &Path, code: &str, works: &[Work]) -> Vec<Published> {
        let mut authors = Authors::default();
        authors.add(ROWLING, "J. K. Rowling");
        authors.add(HERBERT, "Frank Herbert");
        authors.add(ENDE, "Michael Ende");
        authors.add(ROWLING_TWIN, "Joanne K. Rowling");
        let language = crate::language_index(code);
        let meta = Meta { language, pack: "core", month: MONTH, base: MONTH };
        let rows: Vec<Popularity> = works
            .iter()
            .map(|work| Popularity {
                id: work.id,
                score: work.id as f32,
                readers: 0,
                ratings: 0,
                mean_rating: 0.0,
                editions: 1,
            })
            .collect();
        let ranks = segment::ranks(language, MONTH, works, &rows, &authors, &[]);
        let files =
            [("core", segment::segment(&meta, works, &[], &authors)), ("ranks", ranks)];
        let published = files.map(|(pack, bytes)| {
            let file = format!("{code}-{pack}-{MONTH}.bin");
            std::fs::write(directory.join(&file), bytes).unwrap();
            Published { language, pack: pack.to_string(), month: MONTH.to_string(), file }
        });
        published.into()
    }

    fn person(number: u32, bio: &str, name: &str) -> Person {
        Person {
            number,
            bio: bio.to_string(),
            names: vec![name.to_string()],
            identifiers: vec![format!("viaf:{number}")],
            ..Person::default()
        }
    }

    fn write_people(directory: &Path) {
        let english = [
            person(ROWLING, ENGLISH_BIO, "Joanne Rowling"),
            person(HERBERT, ENGLISH_BIO, "Frank Patrick Herbert"),
            person(ENDE, GERMAN_BIO, "Michael Andreas Helmuth Ende"),
        ];
        let german = [person(ROWLING_TWIN, "", "Robert Galbraith")];
        let people = [
            ("en", people_file(MONTH, "en", &english)),
            ("de", people_file(MONTH, "de", &german)),
        ];
        let paths = people.map(|(code, bytes)| {
            let path = directory.join(format!("people-{code}.bin"));
            std::fs::write(&path, bytes).unwrap();
            path
        });
        let people = crate::sidecar::merge(PEOPLE, &paths).unwrap();
        std::fs::write(directory.join("people.bin"), people).unwrap();
    }

    fn release(name: &str) -> PathBuf {
        let directory = scratch(name);
        let english = [
            work(10, "Harry Potter", &[ROWLING]),
            work(12, "Dune", &[HERBERT]),
            work(13, "Momo", &[ENDE]),
        ];
        let german = [
            work(20, "Harry Potter und der Stein", &[ROWLING_TWIN]),
            work(22, "Der Wüstenplanet", &[HERBERT]),
            work(23, "Momo", &[ENDE]),
        ];
        let none = directory.join("none");
        for (code, works) in [("en", &english[..]), ("de", &german[..])] {
            let published = write_language(&directory, code, works);
            write_manifest(
                &none,
                &directory,
                crate::language_index(code),
                true,
                &published,
            );
        }
        let manifest = merged_manifest(&directory, &["en", "de"]);
        std::fs::write(directory.join("manifest.json"), manifest).unwrap();
        let extras = Extras {
            work: 10,
            original_title: "Harry Potter".to_string(),
            ..Extras::default()
        };
        let extras = extras_file(MONTH, "en", &[extras]);
        std::fs::write(directory.join("extras.bin"), extras).unwrap();
        write_people(&directory);
        let works = Works {
            languages: vec!["en".to_string(), "de".to_string()],
            works: vec![(10, vec![(0, 10), (1, 20)])],
            aliases: Vec::new(),
            authors: vec![(ROWLING_TWIN, ROWLING)],
        };
        std::fs::write(directory.join("works.bin"), works.encode()).unwrap();
        directory
    }

    fn write_texts(directory: &Path, name: &str, texts: &[(u32, &str)]) {
        let texts = texts.iter().map(|&(number, text)| (number, text.to_string()));
        let path = directory.join(format!("{name}.bin"));
        std::fs::write(path, translations::file(&texts.collect())).unwrap();
    }

    fn write_bios(directory: &Path, code: &str, bios: &[(u32, &str)]) {
        write_texts(directory, &format!("bios-{code}"), bios);
    }

    #[test]
    fn foreign_bios_are_requested_once_most_read_first() {
        let directory = release("requests");
        let site = Site::from_release(&directory).unwrap();
        let listed = |requests: &[(String, Vec<Request>)]| -> Vec<(String, Vec<u32>)> {
            let authors = |found: &Vec<Request>| found.iter().map(|r| r.work).collect();
            requests.iter().map(|(code, found)| (code.clone(), authors(found))).collect()
        };
        let requests = site.bio_requests(None);
        let expected =
            [("en".to_string(), vec![ENDE]), ("de".to_string(), vec![HERBERT, ROWLING])];
        assert_eq!(listed(&requests), expected);
        let rowling = &requests[1].1[1];
        assert_eq!(rowling.title, "Joanne K. Rowling");
        assert_eq!(rowling.source_title, "J. K. Rowling");
        assert_eq!(
            rowling.authors,
            ["J. K. Rowling", "Robert Galbraith", "Joanne Rowling"]
        );
        assert_eq!(rowling.source_language, Some("en"));
        assert_eq!(rowling.text, ENGLISH_BIO);
        write_bios(&directory, "de", &[(HERBERT, TRANSLATED)]);
        let left = site.bio_requests(Some(&directory));
        assert_eq!(listed(&left)[1].1, [ROWLING]);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn titles_are_requested_where_no_edition_or_label_names_the_work() {
        let directory = release("titles");
        let requested =
            |site: &Site, previous: Option<&Path>| -> Vec<(String, Vec<u32>)> {
                let found = site.title_requests(previous).into_iter();
                found
                    .map(|(code, found)| (code, found.iter().map(|r| r.work).collect()))
                    .collect()
            };
        let site = Site::from_release(&directory).unwrap();
        let expected =
            [("en".to_string(), vec![23, 22]), ("de".to_string(), vec![13, 12])];
        assert_eq!(requested(&site, None), expected);
        let momo = &site.title_requests(None)[1].1[0];
        assert_eq!((momo.text.as_str(), momo.source_language), ("Momo", Some("en")));
        assert_eq!((momo.title.as_str(), momo.source_title.as_str()), ("", ""));
        assert_eq!(momo.authors, ["Michael Ende"]);

        let dune = Extras {
            work: 12,
            titles: vec![("de".to_string(), "Der Wüstenplanet".to_string())],
            ..Extras::default()
        };
        std::fs::write(directory.join("extras.bin"), extras_file(MONTH, "en", &[dune]))
            .unwrap();
        write_texts(&directory, "titles-en", &[(23, "Momo")]);
        let site = Site::from_release(&directory).unwrap();
        let left = [("en".to_string(), vec![22]), ("de".to_string(), vec![13])];
        assert_eq!(requested(&site, Some(&directory)), left);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn people_merge_under_the_authors_own_number() {
        let directory = release("people");
        let people = Site::from_release(&directory).unwrap().people();
        let rowling = &people[&ROWLING];
        assert_eq!(rowling.bio, ENGLISH_BIO);
        assert_eq!(rowling.names, ["Robert Galbraith", "Joanne Rowling"]);
        assert_eq!(rowling.identifiers, ["viaf:100", "viaf:103"]);
        assert!(!people.contains_key(&ROWLING_TWIN));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn stored_translations_fill_only_foreign_bios() {
        let directory = release("bios");
        let german = [(ROWLING, TRANSLATED), (HERBERT, ENGLISH_BIO), (ENDE, TRANSLATED)];
        write_bios(&directory, "de", &german);
        write_bios(&directory, "en", &[(ENDE, ENGLISH_BIO), (ROWLING, ENGLISH_BIO)]);
        write_texts(&directory, "titles-de", &[(13, "Momo, übersetzt")]);
        let site = Site::from_release(&directory).unwrap();
        let text = |number, text: &str| vec![(number, text.to_string())];
        let bios = [("en", text(ENDE, ENGLISH_BIO)), ("de", text(ROWLING, TRANSLATED))];
        assert_eq!(
            site.bios_in(&directory),
            bios.map(|(code, bio)| (code.to_string(), bio))
        );
        assert_eq!(site.translated_titles(&directory)[1].1, text(13, "Momo, übersetzt"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn works_phones_have_no_room_for_are_on_the_website_only() {
        let directory = release("website");
        let english = crate::language_index("en");
        let mut authors = Authors::default();
        authors.add(HERBERT, "Frank Herbert");
        let written = work(50, "A quiet harbour", &[HERBERT]);
        let meta = Meta { language: english, pack: WEB, month: MONTH, base: MONTH };
        let row = |id, score| Popularity {
            id,
            score,
            readers: 0,
            ratings: 0,
            mean_rating: 0.0,
            editions: 1,
        };
        let rows = [row(10, 90.0), row(50, 5.0)];
        let files = [
            (WEB, segment::segment(&meta, &[written], &[], &authors)),
            (WEB_RANKS, segment::ranks(english, MONTH, &[written], &rows, &authors, &[])),
        ];
        for (pack, bytes) in files {
            let name = format!("en-{pack}-{MONTH}.bin");
            assert!(is_web(&name) && !is_web(&format!("en-core-{MONTH}.bin")));
            std::fs::write(directory.join(name), bytes).unwrap();
        }
        let site = Site::from_release(&directory).unwrap();
        for catalogue in
            [&site.catalogues[0], &Catalogue::open(&directory, "en").unwrap()]
        {
            assert_eq!(catalogue.work_count(), 4);
            assert_eq!(catalogue.book(50).unwrap().title, "A quiet harbour");
            assert_eq!((catalogue.score(10), catalogue.score(50)), (90.0, 5.0));
        }
        let manifest = std::fs::read_to_string(directory.join("manifest.json")).unwrap();
        assert!(!manifest.contains(WEB));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn databases_are_written_in_parts_with_aligned_sections() {
        let directory = scratch("parts");
        let sections =
            vec![("meta".to_string(), vec![1; 5]), ("works".to_string(), vec![2; 9])];
        write(&sections, MONTH, &directory, 64).unwrap();
        let index = std::fs::read(directory.join("books.json")).unwrap();
        let index: serde_json::Value = serde_json::from_slice(&index).unwrap();
        assert_eq!(index["parts"], serde_json::json!(["books.bin.000", "books.bin.001"]));
        let parts = ["books.bin.000", "books.bin.001"];
        let whole =
            parts.map(|name| std::fs::read(directory.join(name)).unwrap()).concat();
        assert_eq!(index["size"], whole.len());
        assert_eq!(index["sha256"], hex(&Sha256::digest(&whole)));
        for (entry, (name, bytes)) in sections.iter().enumerate() {
            let entry = &whole[12 + entry * ENTRY_BYTES..][..ENTRY_BYTES];
            let number = |at: usize| {
                u64::from_le_bytes(entry[at..at + 8].try_into().unwrap()) as usize
            };
            let start = number(NAME_BYTES);
            assert!(entry.starts_with(name.as_bytes()) && start % ALIGNMENT == 0);
            assert_eq!(&whole[start..start + number(NAME_BYTES + 8)], bytes);
        }
        std::fs::remove_dir_all(directory).unwrap();
    }
}
