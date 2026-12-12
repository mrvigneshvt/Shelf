//! `books.bin` (`SHWB`), the website database: layout in `tooling/server/README.md`.

use crate::LANGUAGES;
use crate::catalog::{SOURCE_LANGUAGES, detect_language};
use crate::reader::{
    Catalogue, Data, Popularity, Ranks, Reader, Segment, Tag, current_segments, meta,
    u32_at,
};
use crate::segment::{meta_section, put_varint};
use crate::sidecar::{BIOS, EXTRAS, PEOPLE, Person, Sidecar, people_file, texts_file};
use crate::translations::{Request, Translations, write_requests};
use crate::works::Works;
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

pub const MAGIC: &[u8; 4] = b"SHWB";
pub const VERSION: u32 = 2;
pub const PART_BYTES: u64 = 1_900_000_000;
const NAME_BYTES: usize = 24;
const ENTRY_BYTES: usize = NAME_BYTES + 16;
const POPULAR: usize = 2500;
const COVER_ISBNS: usize = 3;
const STAT_BYTES: usize = 10;
const FORM_WEIGHT: f64 = 0.25;
const CHUNK_BYTES: usize = 1 << 20;
const TITLE_REQUESTS: usize = 5000;
const USAGE: &str = "usage: builder web <release dir> <output file> [--bios <dir>]";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AuthorEntry {
    pub number: u32,
    pub language: u16,
    pub segment: u16,
    pub slot: u32,
}

/// What the site looks up beyond the segments: author records by number and per
/// language the cover ISBNs, the similar book pool, the tag weights and the reader
/// counts of every visible work.
#[derive(Debug, Default, PartialEq)]
pub struct Index {
    pub authors: Vec<AuthorEntry>,
    pub isbns: Vec<Vec<(u32, u32)>>,
    pub popular: Vec<Vec<(u32, Vec<u8>)>>,
    pub weights: Vec<Vec<f64>>,
    pub stats: Vec<Data>,
}

/// A loaded release, from its directory or from the website database.
pub struct Site {
    pub month: String,
    pub digest: String,
    pub catalogues: Vec<Catalogue>,
    pub works: Works,
    pub extras: Option<Sidecar>,
    pub people: Option<Sidecar>,
    pub bios: Option<Sidecar>,
    pub titles: Option<Sidecar>,
    pub index: Index,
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

/// Up to `COVER_ISBNS` ISBNs of every work, newest segment first, sorted by work.
fn work_isbns(catalogue: &Catalogue) -> Vec<(u32, u32)> {
    let mut pairs: Vec<(u32, u32)> = catalogue
        .segments
        .iter()
        .rev()
        .flat_map(|segment| {
            let owners = segment.isbn_owners().into_iter();
            owners.map(|(isbn, local)| (segment.work(local), isbn))
        })
        .collect();
    pairs.sort_by_key(|&(work, _)| work);
    pairs.dedup();
    let mut kept = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let owned = kept.iter().rev().take_while(|&&(work, _)| work == pair.0);
        if owned.count() < COVER_ISBNS {
            kept.push(pair);
        }
    }
    kept.shrink_to_fit();
    kept
}

/// The most read works with their tags, the pool similar books come from.
fn popular(catalogue: &Catalogue) -> Vec<(u32, Vec<u8>)> {
    let scored = catalogue.works().iter().map(|&work| (catalogue.score(work), work));
    let mut works: Vec<(f64, u32)> = scored.collect();
    works.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let tagged = works.into_iter().take(POPULAR).map(|(_, work)| {
        let tags = catalogue.facts(work).map(|facts| facts.tags).unwrap_or_default();
        (work, tags)
    });
    tagged.collect()
}

/// Per visible work, in `Catalogue::works` order, `STAT_BYTES`: u32 readers, u32
/// ratings, u8 rating × 20 and u8 editions; zero when the ranks lack it.
fn work_stats(catalogue: &Catalogue) -> Vec<u8> {
    let mut rows = catalogue.ranks.iter().flat_map(Ranks::rows).peekable();
    let mut bytes = Vec::with_capacity(catalogue.works().len() * STAT_BYTES);
    for &work in catalogue.works() {
        while rows.next_if(|(ranked, _)| *ranked < work).is_some() {}
        let found = rows.next_if(|(ranked, _)| *ranked == work).map(|(_, found)| found);
        let found = found.unwrap_or_default();
        bytes.extend(found.readers.to_le_bytes());
        bytes.extend(found.ratings.to_le_bytes());
        bytes.push((found.rating * 20.0).round() as u8);
        bytes.push(found.editions as u8);
    }
    bytes
}

/// The reader counts `work_stats` stored for the visible work at `index`.
pub fn stats_at(stats: &[u8], index: usize) -> Popularity {
    let record = &stats[index * STAT_BYTES..(index + 1) * STAT_BYTES];
    Popularity {
        readers: u32_at(record, 0),
        ratings: u32_at(record, 4),
        rating: f64::from(record[8]) / 20.0,
        editions: u32::from(record[9]),
        ..Popularity::default()
    }
}

/// Rarity of each tag, broad form and audience tags at a quarter.
fn tag_weights(catalogue: &Catalogue) -> Vec<f64> {
    let listed = catalogue.segments.iter().map(|segment| &segment.tags);
    let Some(tags) = listed.max_by_key(|tags| tags.len()) else {
        return Vec::new();
    };
    let works = f64::from(catalogue.work_count());
    let weight = |tag: &Tag| {
        let counts = catalogue.segments.iter().map(|segment| segment.tag_count(tag.id));
        let rarity = (1.0 + works / f64::from(counts.sum::<u32>().max(1))).ln();
        match tag.category.as_str() {
            "form" | "audience" => rarity * FORM_WEIGHT,
            _ => rarity,
        }
    };
    tags.iter().map(weight).collect()
}

impl Index {
    fn derive(catalogues: &[Catalogue]) -> Index {
        let mut index = Index::default();
        let derived = parallel(catalogues, |language, catalogue| {
            let authors = author_entries(language, catalogue);
            let isbns = work_isbns(catalogue);
            let stats = work_stats(catalogue).into();
            (authors, isbns, popular(catalogue), tag_weights(catalogue), stats)
        });
        for (authors, isbns, popular, weights, stats) in derived {
            index.authors.extend(authors);
            index.isbns.push(isbns);
            index.popular.push(popular);
            index.weights.push(weights);
            index.stats.push(stats);
        }
        index.authors.sort_unstable_by_key(|entry| (entry.number, entry.language));
        index
    }
}

fn numbers(bytes: &[u8]) -> impl Iterator<Item = u32> + '_ {
    bytes.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word))
}

fn encoded_numbers(values: impl Iterator<Item = u32>) -> Vec<u8> {
    values.flat_map(u32::to_le_bytes).collect()
}

fn encoded_authors(authors: &[AuthorEntry]) -> Vec<u8> {
    let words = authors.iter().flat_map(|entry| {
        let place = u32::from(entry.language) << 16 | u32::from(entry.segment);
        [entry.number, place, entry.slot]
    });
    encoded_numbers(words)
}

fn decoded_authors(bytes: &[u8]) -> Vec<AuthorEntry> {
    let entries = bytes.as_chunks::<12>().0.iter().map(|entry| {
        let mut words = numbers(entry);
        let (number, place) = (words.next().unwrap_or(0), words.next().unwrap_or(0));
        AuthorEntry {
            number,
            language: (place >> 16) as u16,
            segment: place as u16,
            slot: words.next().unwrap_or(0),
        }
    });
    entries.collect()
}

fn encoded_popular(popular: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (work, tags) in popular {
        put_varint(&mut bytes, *work);
        put_varint(&mut bytes, tags.len() as u32);
        bytes.extend_from_slice(tags);
    }
    bytes
}

fn decoded_popular(bytes: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut reader = Reader::new(bytes);
    let mut popular = Vec::new();
    while reader.has_more() {
        let work = reader.varint();
        let count = reader.varint() as usize;
        popular.push((work, reader.take(count).to_vec()));
    }
    popular
}

fn pairs(bytes: &[u8]) -> Vec<(u32, u32)> {
    let words: Vec<u32> = numbers(bytes).collect();
    words.as_chunks::<2>().0.iter().map(|pair| (pair[0], pair[1])).collect()
}

fn weights(bytes: &[u8]) -> Vec<f64> {
    bytes.as_chunks::<8>().0.iter().map(|word| f64::from_le_bytes(*word)).collect()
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
            "ranks" => ranks = Some(Ranks::map(&path).ok_or_else(broken)?),
            _ => segments.push(Segment::map(&path).ok_or_else(broken)?),
        }
    }
    Ok(Catalogue::new(code, current_segments(segments), ranks))
}

/// The website database file: its map and where each section lies.
struct File {
    map: Arc<memmap2::Mmap>,
    sections: HashMap<String, Range<usize>>,
}

impl File {
    fn map(path: &Path) -> Option<File> {
        let file = std::fs::File::open(path).ok()?;
        let map = Arc::new(unsafe { memmap2::Mmap::map(&file) }.ok()?);
        let word =
            |at: usize| Some(u32::from_le_bytes(map.get(at..at + 4)?.try_into().ok()?));
        let long =
            |at: usize| Some(u64::from_le_bytes(map.get(at..at + 8)?.try_into().ok()?));
        if map.get(..4)? != MAGIC || word(4)? != VERSION {
            return None;
        }
        let sections = (0..word(8)? as usize).map(|index| {
            let entry = 12 + index * ENTRY_BYTES;
            let name = std::str::from_utf8(map.get(entry..entry + NAME_BYTES)?).ok()?;
            let start = usize::try_from(long(entry + NAME_BYTES)?).ok()?;
            let end = start
                .checked_add(usize::try_from(long(entry + NAME_BYTES + 8)?).ok()?)?;
            map.get(start..end)?;
            Some((name.trim_end_matches('\0').to_string(), start..end))
        });
        let sections = sections.collect::<Option<_>>()?;
        Some(File { map, sections })
    }

    fn data(&self, name: &str) -> Option<Data> {
        Some(Data::Shared(self.map.clone(), self.sections.get(name)?.clone()))
    }

    fn bytes(&self, name: &str) -> &[u8] {
        self.sections.get(name).map_or(&[], |range| &self.map[range.clone()])
    }

    fn catalogue(&self, code: &str) -> Option<Catalogue> {
        let section = |name: &str| self.bytes(&format!("{code}.{name}"));
        let found = (0..).map_while(|index| self.data(&format!("{code}.{index}")));
        let segments: Vec<Segment> = found.map(Segment::parse).collect::<Option<_>>()?;
        let ranks = match self.data(&format!("{code}.ranks")) {
            Some(data) => Some(Ranks::parse(data)?),
            None => None,
        };
        let mut shown = section("visible").iter().map(|&byte| byte == 1);
        let visible: Vec<Vec<bool>> = segments
            .iter()
            .map(|segment| shown.by_ref().take(segment.work_count()).collect())
            .collect();
        let works: Vec<u32> = numbers(section("works")).collect();
        let scores: Vec<f32> = numbers(section("scores")).map(f32::from_bits).collect();
        let listed: usize = segments.iter().map(Segment::work_count).sum();
        let complete = section("visible").len() == listed && works.len() == scores.len();
        complete
            .then(|| Catalogue::restore(code, segments, ranks, visible, (works, scores)))
    }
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
            language: detect_language(&person.bio).map(|index| SOURCE_LANGUAGES[index]),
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
        let entries = manifest_entries(&manifest);
        let listed = |code: &&str| entries.iter().any(|(language, ..)| language == code);
        let codes: Vec<&str> = LANGUAGES.into_iter().filter(listed).collect();
        let opened =
            parallel(&codes, |_, code| open_catalogue(directory, code, &entries));
        let catalogues = opened.into_iter().collect::<Result<Vec<_>, String>>()?;
        let sidecar = |name: &str, magic| Sidecar::map(magic, &directory.join(name));
        Ok(Site {
            month: month.to_string(),
            digest: String::new(),
            index: Index::derive(&catalogues),
            catalogues,
            works: Works::load(&directory.join("works.bin")).unwrap_or_default(),
            extras: sidecar("extras.bin", EXTRAS),
            people: sidecar("people.bin", PEOPLE),
            bios: None,
            titles: None,
        })
    }

    /// Opens the website database `write` made.
    pub fn open(path: &Path) -> Result<Site, String> {
        let broken = || format!("{} is not a website database", path.display());
        let file = File::map(path).ok_or_else(broken)?;
        let meta = meta(file.bytes("meta"));
        let listed = meta.get("languages").ok_or_else(broken)?;
        let codes: Vec<&str> =
            listed.split(',').filter(|code| !code.is_empty()).collect();
        let opened = parallel(&codes, |_, code| file.catalogue(code));
        let section = |code: &&str, name: &str| file.bytes(&format!("{code}.{name}"));
        let sidecar = |name: &str, magic| Sidecar::parse(magic, file.data(name)?);
        Ok(Site {
            month: meta.get("month").ok_or_else(broken)?.clone(),
            digest: meta.get("digest").cloned().unwrap_or_default(),
            catalogues: opened.into_iter().collect::<Option<_>>().ok_or_else(broken)?,
            works: Works::parse(file.bytes("works")).unwrap_or_default(),
            extras: sidecar("extras", EXTRAS),
            people: sidecar("people", PEOPLE),
            bios: sidecar("bios", BIOS),
            titles: sidecar("titles", BIOS),
            index: Index {
                authors: decoded_authors(file.bytes("authors")),
                isbns: codes.iter().map(|code| pairs(section(code, "isbns"))).collect(),
                popular: codes
                    .iter()
                    .map(|code| decoded_popular(section(code, "popular")))
                    .collect(),
                weights: codes
                    .iter()
                    .map(|code| weights(section(code, "weights")))
                    .collect(),
                stats: codes
                    .iter()
                    .map(|code| file.data(&format!("{code}.stats")).unwrap_or_default())
                    .collect(),
            },
        })
    }

    fn codes(&self) -> Vec<&str> {
        self.catalogues.iter().map(|catalogue| catalogue.language.as_str()).collect()
    }

    /// Every author's merged person by the number their pages use.
    fn people(&self) -> BTreeMap<u32, Person> {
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
        for entry in &self.index.authors {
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
        for entry in &self.index.authors {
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
    fn translated_titles(&self, directory: &Path) -> Vec<(String, Vec<(u32, String)>)> {
        let codes = self.codes();
        let stored = codes.iter().map(|code| (code, texts_in(directory, "titles", code)));
        stored.map(|(code, titles)| (code.to_string(), titles.sorted())).collect()
    }

    /// Per language the stored translations of bios still written in another language,
    /// for authors credited there, by author number.
    fn translated_bios(
        &self,
        profiles: &BTreeMap<u32, Profile>,
        directory: &Path,
    ) -> Vec<(String, Vec<(u32, String)>)> {
        let codes = self.codes();
        parallel(&codes, |language, code| {
            let stored = texts_in(directory, "bios", code);
            let fits = |text: &&str| {
                detect_language(text).is_none_or(|found| SOURCE_LANGUAGES[found] == *code)
            };
            let translated = profiles.iter().filter_map(|(&author, profile)| {
                profile.foreign(language, &codes)?;
                Some((author, stored.get(author).filter(fits)?.to_string()))
            });
            (code.to_string(), translated.collect())
        })
    }

    fn sections(&self, bios: &Path) -> Vec<(String, Cow<'_, [u8]>)> {
        let people = self.people();
        let profiles = self.profiles(&people);
        let persons: Vec<Person> = people.into_values().collect();
        let titles = texts_file(&self.month, self.translated_titles(bios));
        let bios = texts_file(&self.month, self.translated_bios(&profiles, bios));
        let mut sections: Vec<(String, Cow<[u8]>)> = vec![
            ("works".to_string(), self.works.encode().into()),
            ("people".to_string(), people_file(&self.month, "all", &persons).into()),
            ("bios".to_string(), bios.into()),
            ("titles".to_string(), titles.into()),
            ("authors".to_string(), encoded_authors(&self.index.authors).into()),
        ];
        if let Some(extras) = &self.extras {
            sections.push(("extras".to_string(), extras.bytes().into()));
        }
        for language in 0..self.catalogues.len() {
            let code = &self.catalogues[language].language;
            let named = self.language_sections(language).into_iter();
            sections.extend(named.map(|(name, bytes)| (format!("{code}.{name}"), bytes)));
        }
        sections
    }

    /// One language's sections: what `Catalogue::restore` and `Index` take, the ranks
    /// and the segments.
    fn language_sections(&self, language: usize) -> Vec<(String, Cow<'_, [u8]>)> {
        let catalogue = &self.catalogues[language];
        let scores = catalogue.scores().iter().map(|score| score.to_bits());
        let visible = catalogue.visible().iter().flatten();
        let isbns = self.index.isbns[language].iter();
        let weights = self.index.weights[language].iter();
        let derived: [(&str, Vec<u8>); 7] = [
            ("works", encoded_numbers(catalogue.works().iter().copied())),
            ("scores", encoded_numbers(scores)),
            ("visible", visible.map(|&shown| u8::from(shown)).collect()),
            ("isbns", encoded_numbers(isbns.flat_map(|&(work, isbn)| [work, isbn]))),
            ("popular", encoded_popular(&self.index.popular[language])),
            ("weights", weights.flat_map(|weight| weight.to_le_bytes()).collect()),
            ("stats", self.index.stats[language].to_vec()),
        ];
        let mut sections: Vec<(String, Cow<[u8]>)> =
            derived.map(|(name, bytes)| (name.to_string(), bytes.into())).into();
        if let Some(ranks) = &catalogue.ranks {
            sections.push(("ranks".to_string(), ranks.bytes().into()));
        }
        let segments = catalogue.segments.iter().enumerate();
        sections.extend(
            segments.map(|(index, segment)| (index.to_string(), segment.bytes().into())),
        );
        sections
    }

    /// Writes the website database to `output`, replacing it in one rename, with the
    /// bios translated so far in `bios` (`bios-<language>.bin`).
    pub fn write(&self, bios: &Path, output: &Path) -> Result<(), String> {
        let mut sections = self.sections(bios);
        let mut digest = Sha256::new();
        for (name, bytes) in &sections {
            digest.update(name.as_bytes());
            digest.update((bytes.len() as u64).to_le_bytes());
            digest.update(bytes);
        }
        let meta = meta_section(&[
            ("format", VERSION.to_string()),
            ("month", self.month.clone()),
            ("languages", self.codes().join(",")),
            ("digest", hex(&digest.finalize())),
        ]);
        sections.insert(0, ("meta".to_string(), meta.into()));
        let failed = |error: std::io::Error| format!("{}: {error}", output.display());
        let partial = output.with_extension("part");
        let created = std::fs::File::create(&partial).map_err(failed)?;
        let mut file = std::io::BufWriter::new(created);
        file.write_all(&header(&sections)).map_err(failed)?;
        for (_, bytes) in &sections {
            file.write_all(bytes).map_err(failed)?;
        }
        file.flush().map_err(failed)?;
        std::fs::rename(&partial, output).map_err(failed)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn header(sections: &[(String, Cow<[u8]>)]) -> Vec<u8> {
    let mut header = MAGIC.to_vec();
    header.extend(VERSION.to_le_bytes());
    header.extend((sections.len() as u32).to_le_bytes());
    let mut offset = (12 + sections.len() * ENTRY_BYTES) as u64;
    for (name, bytes) in sections {
        let mut padded = [0u8; NAME_BYTES];
        padded[..name.len()].copy_from_slice(name.as_bytes());
        header.extend(padded);
        header.extend(offset.to_le_bytes());
        header.extend((bytes.len() as u64).to_le_bytes());
        offset += bytes.len() as u64;
    }
    header
}

fn texts_in(directory: &Path, kind: &str, code: &str) -> Translations {
    Translations::load(&directory.join(format!("{kind}-{code}.bin")))
}

/// Writes `<output stem>.json` for the release and, when `output` is larger than
/// `part_bytes`, its numbered parts `<output>.0`, `<output>.1`, ….
pub fn write_index(output: &Path, month: &str, part_bytes: u64) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("{}: {error}", output.display());
    let name = output.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let size = std::fs::metadata(output).map_err(failed)?.len();
    let split = size > part_bytes;
    let count = if split { size.div_ceil(part_bytes) } else { 1 };
    let mut file = std::fs::File::open(output).map_err(failed)?;
    let mut digest = Sha256::new();
    let mut parts = Vec::new();
    for number in 0..count {
        let part = format!("{name}.{number}");
        let mut target = match split {
            true => Some(
                std::fs::File::create(output.with_file_name(&part)).map_err(failed)?,
            ),
            false => None,
        };
        let mut chunk = vec![0u8; CHUNK_BYTES];
        let mut left = part_bytes.min(size - number * part_bytes);
        while left > 0 {
            let wanted = left.min(CHUNK_BYTES as u64) as usize;
            file.read_exact(&mut chunk[..wanted]).map_err(failed)?;
            digest.update(&chunk[..wanted]);
            if let Some(target) = &mut target {
                target.write_all(&chunk[..wanted]).map_err(failed)?;
            }
            left -= wanted as u64;
        }
        parts.push(if split { part } else { name.to_string() });
    }
    let index = serde_json::json!({
        "format": VERSION,
        "release": month,
        "size": size,
        "sha256": hex(&digest.finalize()),
        "parts": parts,
    });
    let text = serde_json::to_string_pretty(&index).expect("index json") + "\n";
    std::fs::write(output.with_extension("json"), text).map_err(failed)
}

/// Builds the website database and its `books.json` from a finished release directory.
pub fn build(release: &Path, output: &Path, bios: &Path) -> Result<(), String> {
    let site = Site::from_release(release)?;
    site.write(bios, output)?;
    write_index(output, &site.month, PART_BYTES)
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
    use crate::release::{Published, merged_manifest, write_manifest};
    use crate::segment::{self, Meta, Popularity, Work};
    use crate::sidecar::{Extras, extras_file};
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
    fn database_round_trips_the_release() {
        let directory = release("round-trip");
        let output = directory.join("books.bin");
        build(&directory, &output, &directory).unwrap();
        let first = std::fs::read(&output).unwrap();
        build(&directory, &output, &directory).unwrap();
        assert_eq!(std::fs::read(&output).unwrap(), first);
        let release = Site::from_release(&directory).unwrap();
        let site = Site::open(&output).unwrap();
        assert_eq!(site.month, MONTH);
        assert_eq!(site.digest.len(), 64);
        assert_eq!(site.codes(), ["en", "de"]);
        assert_eq!(site.index, release.index);
        assert_eq!(site.index.authors.len(), 6);
        assert_eq!(site.works, release.works);
        let books = |catalogue: &Catalogue| -> Vec<_> {
            let works = catalogue.works().iter();
            works.map(|&work| (catalogue.book(work), catalogue.score(work))).collect()
        };
        for (ours, theirs) in site.catalogues.iter().zip(&release.catalogues) {
            assert_eq!(ours.works().len(), 3);
            assert_eq!(books(ours), books(theirs));
            assert_eq!(ours.visible(), theirs.visible());
        }
        let extras = |site: &Site| site.extras.as_ref().unwrap().extras_of("en", 10);
        assert_eq!(extras(&site), extras(&release));
        assert!(extras(&site).is_some());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn other_files_are_not_a_database() {
        let directory = release("broken");
        let output = directory.join("books.bin");
        build(&directory, &output, &directory).unwrap();
        let whole = std::fs::read(&output).unwrap();
        std::fs::write(&output, &whole[..whole.len() - 1]).unwrap();
        assert!(Site::open(&output).is_err());
        assert!(Site::open(&directory.join("works.bin")).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn people_merge_under_the_authors_own_number() {
        let directory = release("people");
        let output = directory.join("books.bin");
        build(&directory, &output, &directory).unwrap();
        let site = Site::open(&output).unwrap();
        let people = site.people.unwrap();
        let rowling = people.person_of("all", ROWLING).unwrap();
        assert_eq!(rowling.bio, ENGLISH_BIO);
        assert_eq!(rowling.names, ["Robert Galbraith", "Joanne Rowling"]);
        assert_eq!(rowling.identifiers, ["viaf:100", "viaf:103"]);
        assert_eq!(people.person_of("all", ROWLING_TWIN), None);
        std::fs::remove_dir_all(directory).unwrap();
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
    fn stored_translations_fill_only_foreign_bios() {
        let directory = release("bios");
        let german = [(ROWLING, TRANSLATED), (HERBERT, ENGLISH_BIO), (ENDE, TRANSLATED)];
        write_bios(&directory, "de", &german);
        write_bios(&directory, "en", &[(ENDE, ENGLISH_BIO), (ROWLING, ENGLISH_BIO)]);
        let output = directory.join("books.bin");
        build(&directory, &output, &directory).unwrap();
        let bios = Site::open(&output).unwrap().bios.unwrap();
        assert_eq!(bios.text_of("de", ROWLING).as_deref(), Some(TRANSLATED));
        assert_eq!(bios.text_of("de", HERBERT), None);
        assert_eq!(bios.text_of("de", ENDE), None);
        assert_eq!(bios.text_of("en", ENDE).as_deref(), Some(ENGLISH_BIO));
        assert_eq!(bios.text_of("en", ROWLING), None);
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
    fn translated_titles_reach_the_database() {
        let directory = release("database-titles");
        write_texts(&directory, "titles-de", &[(13, "Momo, übersetzt")]);
        let output = directory.join("books.bin");
        build(&directory, &output, &directory).unwrap();
        let titles = Site::open(&output).unwrap().titles.unwrap();
        assert_eq!(titles.text_of("de", 13).as_deref(), Some("Momo, übersetzt"));
        assert_eq!(titles.text_of("en", 13), None);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn large_databases_are_listed_in_parts() {
        let directory = release("parts");
        let output = directory.join("books.bin");
        build(&directory, &output, &directory).unwrap();
        let whole = std::fs::read(&output).unwrap();
        let index = || -> serde_json::Value {
            let text = std::fs::read(directory.join("books.json")).unwrap();
            serde_json::from_slice(&text).unwrap()
        };
        assert_eq!(index()["parts"], serde_json::json!(["books.bin"]));
        write_index(&output, MONTH, whole.len() as u64 / 2 + 1).unwrap();
        let listed = index();
        assert_eq!(listed["parts"], serde_json::json!(["books.bin.0", "books.bin.1"]));
        assert_eq!(listed["size"], whole.len());
        assert_eq!(listed["sha256"], hex(&Sha256::digest(&whole)));
        let part = |number: u8| {
            std::fs::read(directory.join(format!("books.bin.{number}"))).unwrap()
        };
        assert_eq!([part(0), part(1)].concat(), whole);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
