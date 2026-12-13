//! Writes `books.bin` (`SHWB`), the website database: layout in `tooling/server/README.md`.

use crate::parallel::{self, threads};
use crate::reader::{Book, Catalogue, DIGAR, LibraryCover, Popularity, Ranks};
use crate::search::{main_title, tokenize};
use crate::segment::{meta_section, put_text, put_varint};
use crate::sidecar::{Extras, Person};
use crate::web::{Site, bio_language, tag_weights};
use bytemuck::{Pod, Zeroable, cast_slice};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

pub const MAGIC: &[u8; 4] = b"SHWB";
pub const VERSION: u32 = 3;
pub const ALIGNMENT: usize = 8;
const OPEN_LIBRARY_COVER: u8 = 5;
const COVERED: u16 = 1 << 15;
const COVER_ISBNS: usize = 3;
const WIDE_PREFIX: usize = 32;
const PREFIX_MATCHES: usize = 256;
const TYPO_PREFIX: usize = 7;
const COMMON_TERM: usize = 4;
const FOREIGN_TITLES: usize = 20;
/// Ends each title in `foreign_titles`.
const TITLE_END: u32 = u32::MAX - 1;
/// Left out where a title starts with them, as the reader does with those of a query.
const ARTICLES: [&str; 12] =
    ["the", "a", "an", "der", "die", "das", "le", "la", "les", "el", "los", "las"];
const DICTIONARY_BYTES: usize = 112 << 10;
const DICTIONARY_SAMPLES: usize = 20_000;
const COMPRESSION: i32 = 12;

pub type Sections = Vec<(String, Vec<u8>)>;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct EditionRow {
    work: u32,
    group: u32,
    card: u32,
    series: u32,
    position: u32,
    cover: u32,
    readers: u32,
    ratings: u32,
    popularity: f32,
    year: u16,
    language: u8,
    rating: u8,
    editions: u8,
    cover_source: u8,
    is_companion: u8,
    unused: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AuthorRow {
    number: u32,
    credit: u32,
    born: u32,
    died: u32,
    works: u32,
    unused: u32,
    languages: u64,
}

struct Edition {
    book: Book,
    language: usize,
    score: f64,
    popularity: f64,
    counts: Popularity,
    series: Option<CatalogueSeries>,
}

type CatalogueSeries = (usize, usize, usize);
/// ISBNs by language and work.
type OwnIsbns = FxHashMap<(usize, u32), Vec<u32>>;
type Volumes = BTreeMap<u32, u32>;

struct Series {
    name: String,
    volumes: Volumes,
}

/// Token numbers of one text and how many of them its main title holds.
#[derive(Clone, Default)]
struct Tokens {
    all: Vec<u32>,
    main: usize,
}

fn index_of(sorted: &[u32], value: u32) -> Option<u32> {
    sorted.binary_search(&value).ok().map(|index| index as u32)
}

fn in_parallel<T: Sync, R: Send>(items: &[T], task: impl Fn(&[T]) -> R + Sync) -> Vec<R> {
    let chunks: Vec<&[T]> = items.chunks(items.len().div_ceil(256).max(1)).collect();
    parallel::run(&chunks, threads(), |chunk| task(chunk))
}

/// Starts of each list plus the end of the last, and all lists joined.
fn joined<T: Copy>(lists: impl Iterator<Item = Vec<T>>) -> (Vec<u32>, Vec<T>) {
    let (mut starts, mut items) = (vec![0], Vec::new());
    for list in lists {
        items.extend(list);
        starts.push(u32::try_from(items.len()).expect("section fits 32 bit offsets"));
    }
    (starts, items)
}

fn read_editions(language: usize, catalogue: &Catalogue) -> Vec<Edition> {
    let places: Vec<(usize, usize)> = catalogue
        .visible()
        .iter()
        .enumerate()
        .flat_map(|(segment, shown)| {
            let shown = shown.iter().enumerate().filter(|(_, shown)| **shown);
            shown.map(move |(local, _)| (segment, local))
        })
        .collect();
    let ranks = catalogue.ranks.iter().flat_map(Ranks::rows);
    let counts: FxHashMap<u32, Popularity> = ranks.collect();
    let read = |&(segment, local): &(usize, usize)| {
        let facts = catalogue.segments[segment].facts(local);
        let book = catalogue.book_at(segment, local);
        Edition {
            language,
            score: catalogue.score(book.work),
            popularity: catalogue.popularity(book.work),
            counts: counts.get(&book.work).cloned().unwrap_or_default(),
            series: facts.series.map(|slot| (language, segment, slot)),
            book,
        }
    };
    let chunks = in_parallel(&places, |chunk| chunk.iter().map(read).collect::<Vec<_>>());
    chunks.into_iter().flatten().collect()
}

/// The books of all catalogues, their editions in order of popularity, with every number
/// the sections refer to.
struct Books<'a> {
    site: &'a Site,
    editions: Vec<Edition>,
    groups: Vec<u32>,
    group_of: Vec<u32>,
    members: Vec<Vec<u32>>,
    unified: HashMap<u32, u32>,
    series: Vec<Series>,
    series_of: Vec<(u32, u32)>,
}

impl<'a> Books<'a> {
    fn new(site: &'a Site) -> Books<'a> {
        let mut editions: Vec<Edition> = site
            .catalogues
            .iter()
            .enumerate()
            .flat_map(|(language, catalogue)| read_editions(language, catalogue))
            .collect();
        editions.sort_by(|a, b| {
            b.popularity
                .total_cmp(&a.popularity)
                .then(a.language.cmp(&b.language))
                .then(a.book.work.cmp(&b.book.work))
        });
        let unified = site.works.unified_ids();
        let unified_of = |work: u32| *unified.get(&work).unwrap_or(&work);
        let ids = editions.iter().map(|edition| unified_of(edition.book.work));
        let groups: Vec<u32> = ids.collect::<BTreeSet<_>>().into_iter().collect();
        let group_of: Vec<u32> = editions
            .iter()
            .map(|edition| unified_of(edition.book.work))
            .map(|id| index_of(&groups, id).expect("group of an edition"))
            .collect();
        let mut members: Vec<Vec<u32>> = vec![Vec::new(); groups.len()];
        for (edition, &group) in group_of.iter().enumerate() {
            members[group as usize].push(edition as u32);
        }
        for members in &mut members {
            members.sort_by_key(|&member| editions[member as usize].language);
        }
        let mut books = Books {
            site,
            editions,
            groups,
            group_of,
            members,
            unified,
            series: Vec::new(),
            series_of: Vec::new(),
        };
        books.add_series();
        books
    }

    fn group_of_work(&self, work: u32) -> Option<u32> {
        index_of(&self.groups, *self.unified.get(&work).unwrap_or(&work))
    }

    fn catalogue_series(&self, (language, segment, slot): CatalogueSeries) -> Series {
        let catalogue = &self.site.catalogues[language];
        let listed = catalogue.segments[segment].series(slot);
        let mut volumes = Volumes::new();
        for (index, &work) in listed.members.iter().enumerate() {
            let at = catalogue.facts(work).map_or(0, |facts| facts.position);
            let position = if at > 0 { at } else { index as u32 + 1 };
            if let Some(group) = self.group_of_work(work) {
                volumes.entry(position).or_insert(group);
            }
        }
        Series { name: listed.name, volumes }
    }

    fn add_series(&mut self) {
        let listed: BTreeSet<CatalogueSeries> =
            self.editions.iter().filter_map(|edition| edition.series).collect();
        let listed: Vec<CatalogueSeries> = listed.into_iter().collect();
        let read = parallel::run(&listed, threads(), |&key| self.catalogue_series(key));
        let known: FxHashMap<CatalogueSeries, Series> =
            listed.into_iter().zip(read).collect();

        let numbers: Vec<u32> = (0..self.editions.len() as u32).collect();
        let found = in_parallel(&numbers, |chunk| {
            let resolve = |&edition: &u32| self.resolve_series(edition, &known);
            chunk.iter().map(resolve).collect::<Vec<_>>()
        });
        let mut numbered: HashMap<(String, Vec<(u32, u32)>), u32> = HashMap::new();
        for found in found.into_iter().flatten() {
            let Some((series, position)) = found else {
                self.series_of.push((0, 0));
                continue;
            };
            let volumes = series.volumes.iter().map(|(&at, &group)| (at, group));
            let key = (series.name.clone(), volumes.collect());
            let next = self.series.len() as u32;
            let number = *numbered.entry(key).or_insert(next);
            if number == next {
                self.series.push(series);
            }
            self.series_of.push((number + 1, position));
        }
    }

    /// The series of an edition: its own catalogue's, else one its title names, with
    /// gaps filled from other catalogues whose numbering agrees.
    fn resolve_series(
        &self,
        edition: u32,
        known: &FxHashMap<CatalogueSeries, Series>,
    ) -> Option<(Series, u32)> {
        let own = &self.editions[edition as usize];
        let group = self.group_of[edition as usize];
        let title = own.book.title.to_lowercase();
        let members = self.members[group as usize].iter();
        let mut sources: Vec<(u32, &Series)> = members
            .filter_map(|&member| {
                Some((member, &known[&self.editions[member as usize].series?]))
            })
            .collect();
        sources.sort_by_key(|(member, series)| {
            (*member != edition, !title.contains(&series.name.to_lowercase()))
        });
        let &(first, main) = sources.first()?;
        let mut volumes = main.volumes.clone();
        let agreeing: Vec<&Volumes> = sources[1..]
            .iter()
            .map(|(_, series)| &series.volumes)
            .filter(|theirs| agrees(&volumes, theirs))
            .collect();
        let last = |found: &Volumes| found.keys().next_back().copied().unwrap_or(0);
        let complete = agreeing.iter().filter(|theirs| is_gapless(theirs));
        let end = complete.map(|theirs| last(theirs)).fold(last(&volumes), u32::max);
        for theirs in agreeing {
            let open = is_gapless(theirs);
            for (&at, &group) in theirs.iter().filter(|(at, _)| open || **at <= end) {
                volumes.entry(at).or_insert(group);
            }
        }
        let name = match self.editions[first as usize].language == own.language {
            true => main.name.clone(),
            false => self.local_name(own.language, &volumes, known)?,
        };
        let position = volumes.iter().find(|(_, known)| **known == group);
        let position = position.map_or(0, |(&at, _)| at);
        Some((Series { name, volumes }, position))
    }

    /// The name most volumes give the series in `language`.
    fn local_name(
        &self,
        language: usize,
        volumes: &Volumes,
        known: &FxHashMap<CatalogueSeries, Series>,
    ) -> Option<String> {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        let members = volumes.values().flat_map(|&group| &self.members[group as usize]);
        for &member in members {
            let edition = &self.editions[member as usize];
            if let Some(series) = edition.series.filter(|_| edition.language == language)
            {
                *counts.entry(&known[&series].name).or_default() += 1;
            }
        }
        let most = counts.into_iter().max_by_key(|&(name, count)| (count, Reverse(name)));
        most.map(|(name, _)| name.to_string())
    }

    fn ids(&self) -> Vec<[u32; 2]> {
        let mut ids: BTreeMap<u32, u32> = BTreeMap::new();
        for (index, &id) in self.groups.iter().enumerate() {
            ids.insert(id, index as u32);
        }
        for (&id, &unified) in &self.unified {
            if let Some(group) = index_of(&self.groups, unified) {
                ids.insert(id, group);
            }
        }
        let ranks = self.site.catalogues.iter().filter_map(|known| known.ranks.as_ref());
        for &(old, work) in ranks.flat_map(|ranks| ranks.aliases()) {
            if let Some(group) = self.group_of_work(work) {
                ids.entry(old).or_insert(group);
            }
        }
        ids.into_iter().map(|(id, group)| [id, group]).collect()
    }

    fn isbns(&self) -> (Vec<[u32; 2]>, OwnIsbns) {
        let numbers = self.editions.iter().enumerate();
        let editions: FxHashMap<(usize, u32), u32> = numbers
            .map(|(number, edition)| {
                ((edition.language, edition.book.work), number as u32)
            })
            .collect();
        let mut owners: BTreeMap<u32, u32> = BTreeMap::new();
        let mut owned: OwnIsbns = FxHashMap::default();
        for (language, catalogue) in self.site.catalogues.iter().enumerate() {
            for segment in catalogue.segments.iter().rev() {
                for (isbn, local) in segment.isbn_owners() {
                    let key = (language, segment.work(local));
                    let Some(&edition) = editions.get(&key) else { continue };
                    owners.entry(isbn).or_insert(edition);
                    let listed = owned.entry(key).or_default();
                    if listed.len() < COVER_ISBNS && !listed.contains(&isbn) {
                        listed.push(isbn);
                    }
                }
            }
        }
        (owners.into_iter().map(|(isbn, edition)| [isbn, edition]).collect(), owned)
    }
}

fn is_gapless(volumes: &Volumes) -> bool {
    volumes.keys().copied().eq(1..=volumes.len() as u32)
}

/// Whether two numberings of a series share a volume and never contradict each other.
fn agrees(ours: &Volumes, theirs: &Volumes) -> bool {
    let place = |group: &u32| ours.iter().find(|(_, known)| *known == group);
    let shares = theirs.iter().any(|(at, group)| ours.get(at) == Some(group));
    shares
        && theirs.iter().all(|(at, group)| {
            ours.get(at).is_none_or(|known| known == group)
                && place(group).is_none_or(|(known, _)| known == at)
        })
}

/// Every word of every text, numbered in alphabetical order.
struct Vocabulary {
    terms: Vec<String>,
    texts: Vec<Tokens>,
}

impl Vocabulary {
    fn new(texts: &[&str]) -> Vocabulary {
        let chunks = in_parallel(texts, |chunk| {
            let mut numbers: FxHashMap<String, u32> = FxHashMap::default();
            let tokens = chunk.iter().map(|text| {
                let main = tokenize(main_title(text)).len();
                let all = tokenize(text).into_iter().map(|token| {
                    let next = numbers.len() as u32;
                    *numbers.entry(token).or_insert(next)
                });
                Tokens { all: all.collect(), main }
            });
            let tokens: Vec<Tokens> = tokens.collect();
            (numbers, tokens)
        });
        let distinct: FxHashSet<&String> =
            chunks.iter().flat_map(|(numbers, _)| numbers.keys()).collect();
        let mut terms: Vec<String> = distinct.into_iter().cloned().collect();
        terms.sort_unstable();
        let renumbered = parallel::run(&chunks, threads(), |(numbers, tokens)| {
            let mut places = vec![0; numbers.len()];
            for (term, &number) in numbers {
                let place = terms.binary_search(term).expect("known term");
                places[number as usize] = place as u32;
            }
            let mut tokens = tokens.clone();
            let all = tokens.iter_mut().flat_map(|tokens| &mut tokens.all);
            all.for_each(|token| *token = places[*token as usize]);
            tokens
        });
        Vocabulary { terms, texts: renumbered.into_iter().flatten().collect() }
    }

    fn sections(&self, postings: &[Vec<u32>]) -> Sections {
        let bytes = self.terms.iter().map(|term| term.as_bytes().to_vec());
        let (starts, bytes) = joined(bytes);
        let (posting_starts, listed) = joined(postings.iter().cloned());
        let (prefixes, matches) = self.prefixes(postings);
        vec![
            section("term_starts", &starts),
            ("terms".to_string(), bytes),
            section("posting_starts", &posting_starts),
            section("postings", &listed),
            section("prefixes", &prefixes),
            section("prefix_matches", &matches),
            section("typos", &self.typos(postings)),
        ]
    }

    /// For every prefix of more than `WIDE_PREFIX` terms, as `[first term, end, start]`,
    /// its most popular editions.
    fn prefixes(&self, postings: &[Vec<u32>]) -> (Vec<[u32; 3]>, Vec<u32>) {
        let mut ranges: BTreeSet<(usize, Reverse<usize>)> = BTreeSet::new();
        let longest = self.terms.iter().map(|term| term.chars().count()).max();
        for length in 1..=longest.unwrap_or(0) {
            let prefix = |term: &String| {
                let end = term.char_indices().nth(length - 1);
                end.map(|(at, last)| term[..at + last.len_utf8()].to_string())
            };
            let mut first = 0;
            for run in self.terms.chunk_by(|left, right| prefix(left) == prefix(right)) {
                let end = first + run.len();
                if run.len() > WIDE_PREFIX && prefix(&run[0]).is_some() {
                    ranges.insert((first, Reverse(end)));
                }
                first = end;
            }
        }
        let ranges: Vec<(usize, usize)> =
            ranges.into_iter().map(|(first, Reverse(end))| (first, end)).collect();
        let matches = parallel::run(&ranges, threads(), |&(first, end)| {
            let heads = postings[first..end].iter();
            let heads = heads.flat_map(|list| list.iter().take(PREFIX_MATCHES));
            let mut best: Vec<u32> = heads.copied().collect();
            best.sort_unstable();
            best.dedup();
            best.truncate(PREFIX_MATCHES);
            best
        });
        let (starts, matches) = joined(matches.into_iter());
        let rows = ranges.iter().zip(starts);
        let rows = rows.map(|(&(first, end), start)| [first as u32, end as u32, start]);
        (rows.chain([[u32::MAX, u32::MAX, matches.len() as u32]]).collect(), matches)
    }

    /// `[hash, term]` of every term with up to two characters left out, for lookups of
    /// misspelled words.
    fn typos(&self, postings: &[Vec<u32>]) -> Vec<[u32; 2]> {
        let numbered: Vec<(u32, &String)> =
            (0..).zip(&self.terms).filter(|(_, term)| is_word(term)).collect();
        let chunks = in_parallel(&numbered, |chunk| {
            let mut found = Vec::new();
            for &(number, term) in chunk {
                let uses = postings[number as usize].len();
                let length = term.chars().count();
                let removed = match uses {
                    0 => continue,
                    COMMON_TERM.. if length >= 5 => 2,
                    _ => 1,
                };
                let hashes = shortened(term, removed).into_iter();
                found.extend(hashes.map(|text| [hash(&text), number]));
            }
            found
        });
        let mut typos: Vec<[u32; 2]> = chunks.into_iter().flatten().collect();
        typos.sort_unstable();
        typos.dedup();
        typos
    }
}

fn is_word(term: &str) -> bool {
    term.chars().count() >= 3 && !term.contains(|character: char| character.is_numeric())
}

/// The first characters of `term` without up to `removed` of them.
fn shortened(term: &str, removed: usize) -> BTreeSet<String> {
    let start: String = term.chars().take(TYPO_PREFIX).collect();
    let mut found = BTreeSet::from([start]);
    for _ in 0..removed {
        let shorter = found.iter().flat_map(|text| {
            text.char_indices().map(|(at, character)| {
                format!("{}{}", &text[..at], &text[at + character.len_utf8()..])
            })
        });
        let shorter: Vec<String> = shorter.collect();
        found.extend(shorter);
    }
    found
}

/// The words a title is looked up by: all but a leading article.
fn title_words(title: &str) -> Vec<String> {
    let mut words = tokenize(title);
    if words.len() > 1 && ARTICLES.contains(&words[0].as_str()) {
        words.remove(0);
    }
    words
}

/// `[hash of the words, edition]` of every whole and main title, most popular first.
fn title_hashes(
    editions: &[Edition],
    foreign: impl Iterator<Item = (u32, String)>,
) -> Vec<[u32; 2]> {
    let numbers: Vec<u32> = (0..editions.len() as u32).collect();
    let chunks = in_parallel(&numbers, |chunk| {
        let hashes = chunk.iter().flat_map(|&number| {
            let book = &editions[number as usize].book;
            let titles = [book.title.as_str(), book.alternate.as_str()];
            let titles = titles.into_iter().flat_map(|title| [title, main_title(title)]);
            let words = titles.map(title_words).filter(|words| !words.is_empty());
            words.map(move |words| [hash(&words.join(" ")), number])
        });
        hashes.collect::<Vec<_>>()
    });
    let mut hashes = chunks.concat();
    hashes.extend(
        foreign.map(|(number, title)| [hash(&title_words(&title).join(" ")), number]),
    );
    hashes.sort_unstable();
    hashes.dedup();
    hashes
}

/// `[hash of the words, credit]` of every name, to find authors by name.
fn credit_hashes(names: &[&str]) -> Vec<[u32; 2]> {
    let chunks = in_parallel(names, |chunk| {
        chunk.iter().map(|name| hash(&tokenize(name).join(" "))).collect::<Vec<u32>>()
    });
    let mut hashes: Vec<[u32; 2]> = chunks
        .into_iter()
        .flatten()
        .zip(0..)
        .map(|(hash, credit)| [hash, credit])
        .collect();
    hashes.sort_unstable();
    hashes
}

/// FNV-1a, which the server repeats for the words of a query.
fn hash(text: &str) -> u32 {
    let mix = |hash: u32, byte: u8| (hash ^ u32::from(byte)).wrapping_mul(16_777_619);
    text.bytes().fold(2_166_136_261, mix)
}

fn section<T: Pod>(name: &str, items: &[T]) -> (String, Vec<u8>) {
    (name.to_string(), cast_slice(items).to_vec())
}

fn put_numbers(buffer: &mut Vec<u8>, numbers: &[u32]) {
    put_varint(buffer, numbers.len() as u32);
    numbers.iter().for_each(|&number| put_varint(buffer, number));
}

fn put_title(buffer: &mut Vec<u8>, title: &Tokens) {
    put_numbers(buffer, &title.all);
    put_varint(buffer, title.main as u32);
}

fn put_pairs(buffer: &mut Vec<u8>, pairs: &[(String, String)]) {
    put_varint(buffer, pairs.len() as u32);
    for (key, value) in pairs {
        put_text(buffer, key);
        put_text(buffer, value);
    }
}

/// Named things with the words of their names: `[row start]` and the rows.
fn named(names: &[&str], tokens: &[Tokens]) -> (Vec<u32>, Vec<u8>) {
    let rows = names.iter().zip(tokens).map(|(name, tokens)| {
        let mut row = Vec::new();
        put_numbers(&mut row, &tokens.all);
        put_text(&mut row, name);
        row
    });
    joined(rows)
}

/// Records compressed on their own with one shared dictionary.
fn compressed(name: &str, records: &[Vec<u8>]) -> Sections {
    let step = records.len().div_ceil(DICTIONARY_SAMPLES).max(1);
    let samples: Vec<&Vec<u8>> =
        records.iter().step_by(step).filter(|record| record.len() > 8).collect();
    let dictionary =
        zstd::dict::from_samples(&samples, DICTIONARY_BYTES).unwrap_or_default();
    let prepared = zstd::dict::EncoderDictionary::copy(&dictionary, COMPRESSION);
    let chunks = in_parallel(records, |chunk| {
        let mut compressor =
            zstd::bulk::Compressor::with_prepared_dictionary(&prepared).expect("zstd");
        compressor.include_contentsize(true).expect("zstd sizes");
        compressor.include_checksum(false).expect("zstd checksums");
        let compress = |record: &Vec<u8>| match record.is_empty() {
            true => Vec::new(),
            false => compressor.compress(record).expect("compress record"),
        };
        chunk.iter().map(compress).collect::<Vec<_>>()
    });
    let (starts, bytes) = joined(chunks.into_iter().flatten());
    vec![
        section(&format!("{name}_starts"), &starts),
        (name.to_string(), bytes),
        (format!("{name}_dictionary"), dictionary),
    ]
}

impl Books<'_> {
    /// The most popular edition of a book.
    fn first_member(&self, group: usize) -> u32 {
        *self.members[group].iter().min().expect("edition of a book")
    }

    /// Per book its titles in languages that hold no edition of it: those of Wikidata, the
    /// original one and machine translations, by unified number in `machine`.
    fn foreign_titles(&self, machine: &Bios) -> Vec<Vec<String>> {
        let mut found: Vec<Vec<String>> = vec![Vec::new(); self.groups.len()];
        for catalogue in &self.site.catalogues {
            let extras = self.site.extras.as_ref();
            let extras = extras.and_then(|extras| extras.extras(&catalogue.language));
            for extras in extras.unwrap_or_default() {
                let Some(group) = self.group_of_work(extras.work) else {
                    continue;
                };
                let titles = extras.titles.into_iter().map(|(_, title)| title);
                found[group as usize].extend(titles.chain([extras.original_title]));
            }
        }
        for (id, titles) in self.groups.iter().zip(&mut found) {
            let machine = machine.get(id).into_iter().flatten();
            titles.extend(machine.map(|(_, title)| title.clone()));
        }
        for (group, titles) in found.iter_mut().enumerate() {
            let editions = self.members[group].iter();
            let books = editions.map(|&number| &self.editions[number as usize].book);
            let own = books.flat_map(|book| [&book.title, &book.alternate]);
            let own = own.flat_map(|title| [title.as_str(), main_title(title)]);
            let mut known: FxHashSet<Vec<String>> = own.map(title_words).collect();
            known.insert(Vec::new());
            titles.retain(|title| known.insert(title_words(title)));
            titles.truncate(FOREIGN_TITLES);
        }
        found
    }

    fn details(
        &self,
        isbns: &OwnIsbns,
        titles: &FxHashMap<u32, Vec<(String, String)>>,
    ) -> Vec<Vec<u8>> {
        let mut records = vec![Vec::new(); self.editions.len()];
        for language in 0..self.site.catalogues.len() {
            let is_own = |&number: &usize| self.editions[number].language == language;
            let numbers: Vec<usize> = (0..self.editions.len()).filter(is_own).collect();
            let found = self.language_details(language, &numbers, isbns, titles);
            for (number, record) in numbers.into_iter().zip(found) {
                records[number] = record;
            }
        }
        records
    }

    /// The records of editions in one language. The extras of all languages would not fit
    /// in memory together.
    fn language_details(
        &self,
        language: usize,
        numbers: &[usize],
        isbns: &OwnIsbns,
        titles: &FxHashMap<u32, Vec<(String, String)>>,
    ) -> Vec<Vec<u8>> {
        let catalogue = &self.site.catalogues[language];
        let extras = self.site.extras.as_ref();
        let found = extras.and_then(|extras| extras.extras(&catalogue.language));
        let found = found.unwrap_or_default().into_iter();
        let known: FxHashMap<u32, Extras> =
            found.map(|extras| (extras.work, extras)).collect();
        let record = |&number: &usize| {
            let edition = &self.editions[number];
            let work = edition.book.work;
            let description = catalogue.description(work);
            let extras = known.get(&work);
            let isbns = isbns.get(&(language, work));
            let group = self.group_of[number];
            let is_first = self.members[group as usize][0] == number as u32;
            let titles = titles.get(&self.groups[group as usize]).filter(|_| is_first);
            if description.is_none() && extras.is_none() && isbns.is_none() {
                return Vec::new();
            }
            let mut record = Vec::new();
            let translated = description.as_ref().is_some_and(|found| found.translated);
            record.push(u8::from(translated));
            put_text(&mut record, description.as_ref().map_or("", |found| &found.text));
            put_numbers(&mut record, isbns.map_or(&[], Vec::as_slice));
            put_pairs(&mut record, titles.map_or(&[], Vec::as_slice));
            record.extend(extras.cloned().unwrap_or_default().encode());
            record
        };
        let chunks =
            in_parallel(numbers, |chunk| chunk.iter().map(record).collect::<Vec<_>>());
        chunks.into_iter().flatten().collect()
    }

    /// Per language its editions, the year of each with a mark for covers, and per tag
    /// the places of its editions in that list.
    fn languages(&self) -> Sections {
        let count = self.site.catalogues.len();
        let (mut listed, mut years) = (vec![Vec::new(); count], vec![Vec::new(); count]);
        let weighted: Vec<_> = self.site.catalogues.iter().map(tag_weights).collect();
        let mut tagged: Vec<Vec<Vec<u32>>> =
            weighted.iter().map(|tags| vec![Vec::new(); tags.len()]).collect();
        for (number, edition) in self.editions.iter().enumerate() {
            let language = edition.language;
            let place = listed[language].len() as u32;
            let tags: BTreeSet<&u8> = edition.book.tags.iter().collect();
            for &tag in tags {
                tagged[language][usize::from(tag)].push(place);
            }
            let book = &edition.book;
            let has_cover = book.cover != 0 || book.library_cover.is_some();
            listed[language].push(number as u32);
            years[language].push(book.year as u16 | if has_cover { COVERED } else { 0 });
        }
        let tags = weighted.iter().zip(&tagged).map(|(tags, tagged)| {
            let mut bytes = Vec::new();
            for ((tag, weight), works) in tags.iter().zip(tagged) {
                put_text(&mut bytes, &tag.slug);
                put_text(&mut bytes, &tag.label);
                put_text(&mut bytes, &tag.category);
                put_varint(&mut bytes, works.len() as u32);
                bytes.extend((*weight as f32).to_le_bytes());
            }
            bytes
        });
        let (tag_starts, tags) = joined(tags);
        let (listed_starts, listed) = joined(listed.into_iter());
        let (tagged_starts, tagged) = joined(tagged.into_iter().flatten());
        vec![
            section("listed_starts", &listed_starts),
            section("listed", &listed),
            section("listed_years", &years.concat()),
            section("tag_starts", &tag_starts),
            ("tags".to_string(), tags),
            section("tagged_starts", &tagged_starts),
            section("tagged", &tagged),
        ]
    }
}

/// The authors of all editions by number: the editions crediting them, most read first.
struct Authors<'a> {
    numbers: Vec<u32>,
    aliases: HashMap<u32, u32>,
    credits: Vec<(u32, &'a str)>,
    credit_of: FxHashMap<(u32, &'a str), u32>,
    works: Vec<Vec<u32>>,
}

impl<'a> Authors<'a> {
    fn new(books: &'a Books) -> Authors<'a> {
        let aliases: HashMap<u32, u32> =
            books.site.works.authors.iter().copied().collect();
        let own = |number: u32| *aliases.get(&number).unwrap_or(&number);
        let credited = books.editions.iter().flat_map(|edition| &edition.book.authors);
        let numbers: BTreeSet<u32> = credited.map(|author| own(author.number)).collect();
        let numbers: Vec<u32> = numbers.into_iter().collect();
        let mut works: Vec<Vec<u32>> = vec![Vec::new(); numbers.len()];
        let (mut credits, mut credit_of) = (Vec::new(), FxHashMap::default());
        for (number, edition) in books.editions.iter().enumerate() {
            for author in &edition.book.authors {
                let index = index_of(&numbers, own(author.number)).expect("author");
                works[index as usize].push(number as u32);
                credit_of.entry((author.number, author.name.as_str())).or_insert_with(
                    || {
                        credits.push((index, author.name.as_str()));
                        credits.len() as u32 - 1
                    },
                );
            }
        }
        Authors { numbers, aliases, credits, credit_of, works }
    }

    fn ids(&self) -> Vec<[u32; 2]> {
        let own = self.numbers.iter().map(|&number| (number, number));
        let aliases = self.aliases.iter().map(|(&alias, &number)| (alias, number));
        let ids: BTreeMap<u32, u32> = aliases.chain(own).collect();
        let found = ids.into_iter();
        found.filter_map(|(id, own)| Some([id, index_of(&self.numbers, own)?])).collect()
    }

    /// The other names of each credit's author.
    fn other_names(&self, people: &People) -> Vec<String> {
        let names = self.credits.iter().map(|&(author, _)| {
            let person = people.get(&self.numbers[author as usize]);
            person.map_or_else(String::new, |person| person.names.join(" "))
        });
        names.collect()
    }

    fn sections(&self, books: &Books, people: &People, bios: &Bios) -> Sections {
        let mut born: FxHashMap<u32, u32> = FxHashMap::default();
        for catalogue in &books.site.catalogues {
            for segment in &catalogue.segments {
                for slot in 0..segment.author_count as u32 {
                    let record = segment.author(slot);
                    let own = self.aliases.get(&record.number);
                    let year = born.entry(*own.unwrap_or(&record.number)).or_default();
                    *year = record.born.max(*year);
                }
            }
        }
        let mut listed: Vec<Vec<u32>> = Vec::with_capacity(self.works.len());
        let mut rows: Vec<AuthorRow> = Vec::with_capacity(self.works.len());
        let mut records = Vec::with_capacity(self.works.len());
        let mut start = 0;
        for (index, editions) in self.works.iter().enumerate() {
            let number = self.numbers[index];
            let edition = |number: &u32| &books.editions[*number as usize];
            let languages = editions.iter().map(|number| edition(number).language);
            let first = editions.iter().min_by_key(|number| edition(number).language);
            let credited = first.and_then(|number| {
                let authors = edition(number).book.authors.iter();
                let mut credits = authors
                    .map(|author| self.credit_of[&(author.number, author.name.as_str())]);
                credits.find(|&credit| self.credits[credit as usize].0 == index as u32)
            });
            let mut by_score = editions.clone();
            by_score.sort_by(|a, b| {
                let (a, b) = (edition(a), edition(b));
                b.score.total_cmp(&a.score).then(a.language.cmp(&b.language))
            });
            let mut seen = FxHashSet::default();
            let groups = by_score.iter().map(|&number| books.group_of[number as usize]);
            let groups: Vec<u32> = groups.filter(|&group| seen.insert(group)).collect();
            let person = people.get(&number);
            rows.push(AuthorRow {
                number,
                credit: credited.expect("credit of an author"),
                born: born.get(&number).copied().unwrap_or(0),
                died: person.map_or(0, |person| u32::from(person.died)),
                works: start,
                unused: 0,
                languages: languages.fold(0, |bits, language| bits | 1 << language),
            });
            start += groups.len() as u32;
            listed.push(groups);
            let translated = bios.get(&number).map_or(&[][..], Vec::as_slice);
            let record = person.map(|person| {
                let mut record = Vec::new();
                let language = bio_language(&person.bio).unwrap_or_default();
                put_text(&mut record, language);
                put_text(&mut record, &person.bio);
                put_texts(&mut record, &person.names);
                put_texts(&mut record, &person.identifiers);
                put_pairs(&mut record, translated);
                record
            });
            records.push(record.unwrap_or_default());
        }
        rows.push(AuthorRow { works: start, ..AuthorRow::zeroed() });
        let mut sections = vec![
            section("authors", &rows),
            section("author_works", &listed.concat()),
            section("author_ids", &self.ids()),
        ];
        sections.extend(compressed("people", &records));
        sections
    }
}

fn put_texts(buffer: &mut Vec<u8>, texts: &[String]) {
    put_varint(buffer, texts.len() as u32);
    texts.iter().for_each(|text| put_text(buffer, text));
}

type People = BTreeMap<u32, Person>;
type Bios = FxHashMap<u32, Vec<(String, String)>>;

/// Translations per number as `(language, text)`.
fn by_number(languages: Vec<(String, Vec<(u32, String)>)>) -> Bios {
    let mut found = Bios::default();
    for (code, texts) in languages {
        for (number, text) in texts {
            found.entry(number).or_default().push((code.clone(), text));
        }
    }
    found
}

/// Every section of the database, with the translations in `translated`.
pub fn sections(site: &Site, translated: &Path) -> Sections {
    let books = Books::new(site);
    let authors = Authors::new(&books);
    let editions = &books.editions;
    let people = site.people();

    let titles = editions.iter().flat_map(|Edition { book, .. }| {
        [book.title.as_str(), book.subtitle.as_str(), book.alternate.as_str()]
    });
    let credited: Vec<&str> = authors.credits.iter().map(|(_, name)| *name).collect();
    let series: Vec<&str> =
        books.series.iter().map(|series| series.name.as_str()).collect();
    let other_names = authors.other_names(&people);
    let machine = by_number(site.translated_titles(translated));
    let foreign = books.foreign_titles(&machine);
    let texts: Vec<&str> = titles
        .chain(credited.iter().copied())
        .chain(other_names.iter().map(String::as_str))
        .chain(series.iter().copied())
        .chain(foreign.iter().flatten().map(String::as_str))
        .collect();
    let vocabulary = Vocabulary::new(&texts);
    let (titles, names) = vocabulary.texts.split_at(3 * editions.len());
    let (credit_tokens, names) = names.split_at(credited.len());
    let (other_tokens, names) = names.split_at(credited.len());
    let (series_tokens, mut foreign_tokens) = names.split_at(series.len());
    let foreign_terms: Vec<Vec<u32>> = foreign
        .iter()
        .map(|titles| {
            let (own, rest) = foreign_tokens.split_at(titles.len());
            foreign_tokens = rest;
            own.iter()
                .flat_map(|title| title.all.iter().copied().chain([TITLE_END]))
                .collect()
        })
        .collect();

    let mut postings: Vec<Vec<u32>> = vec![Vec::new(); vocabulary.terms.len()];
    let mut cards = Vec::new();
    let mut rows = Vec::with_capacity(editions.len());
    for (number, edition) in editions.iter().enumerate() {
        let [title, subtitle, alternate] = &titles[3 * number..][..3] else {
            unreachable!("three texts per edition")
        };
        let book = &edition.book;
        let (series, position) = books.series_of[number];
        let credits: Vec<u32> = book
            .authors
            .iter()
            .map(|author| authors.credit_of[&(author.number, author.name.as_str())])
            .collect();
        let named = credits.iter().map(|&credit| credit as usize);
        let named =
            named.flat_map(|credit| [&credit_tokens[credit], &other_tokens[credit]]);
        let numbered =
            series.checked_sub(1).map(|series| &series_tokens[series as usize]);
        for tokens in [title, alternate].into_iter().chain(named).chain(numbered) {
            for &token in &tokens.all {
                let list = &mut postings[token as usize];
                if list.last() != Some(&(number as u32)) {
                    list.push(number as u32);
                }
            }
        }
        let group = books.group_of[number] as usize;
        let is_first = books.first_member(group) == number as u32;
        let terms = foreign_terms[group].iter().filter(|_| is_first);
        for &token in terms.filter(|&&token| token != TITLE_END) {
            let list = &mut postings[token as usize];
            if list.last() != Some(&(number as u32)) {
                list.push(number as u32);
            }
        }
        let card = u32::try_from(cards.len()).expect("cards fit 32 bit offsets");
        put_title(&mut cards, title);
        put_title(&mut cards, alternate);
        put_numbers(&mut cards, &subtitle.all);
        put_numbers(&mut cards, &credits);
        put_varint(&mut cards, book.tags.len() as u32);
        cards.extend(&book.tags);
        for text in [&book.title, &book.subtitle, &book.alternate] {
            put_text(&mut cards, text);
        }
        rows.push(row(&books, number, (card, series, position)));
    }

    let (member_starts, members) = joined(books.members.iter().cloned());
    let (isbns, owned) = books.isbns();
    let (credit_starts, credit_rows) = named(&credited, credit_tokens);
    let foreign = foreign.into_iter().enumerate().flat_map(|(group, titles)| {
        let number = books.first_member(group);
        titles.into_iter().map(move |title| (number, title))
    });
    let (foreign_starts, foreign_terms) = joined(foreign_terms.into_iter());
    let (name_starts, names) = joined(other_tokens.iter().map(|name| name.all.clone()));
    let (series_starts, series_rows) = named(&series, series_tokens);
    let (volume_starts, volumes) = joined(books.series.iter().map(|series| {
        series.volumes.iter().map(|(&at, &group)| [at, group]).collect::<Vec<_>>()
    }));
    let credit_authors: Vec<u32> =
        authors.credits.iter().map(|(author, _)| *author).collect();
    let codes: Vec<&str> =
        site.catalogues.iter().map(|catalogue| catalogue.language.as_str()).collect();
    let meta = meta_section(&[
        ("format", VERSION.to_string()),
        ("month", site.month.clone()),
        ("languages", codes.join(",")),
    ]);
    let mut sections = vec![
        ("meta".to_string(), meta),
        section("editions", &rows),
        ("cards".to_string(), cards),
        section("groups", &books.groups),
        section("member_starts", &member_starts),
        section("members", &members),
        section("ids", &books.ids()),
        section("isbns", &isbns),
        section("credit_authors", &credit_authors),
        section("credit_hashes", &credit_hashes(&credited)),
        section("credit_name_starts", &name_starts),
        section("credit_names", &names),
        section("foreign_title_starts", &foreign_starts),
        section("foreign_titles", &foreign_terms),
        section("title_hashes", &title_hashes(editions, foreign)),
        section("credit_starts", &credit_starts),
        ("credits".to_string(), credit_rows),
        section("series_starts", &series_starts),
        ("series".to_string(), series_rows),
        section("volume_starts", &volume_starts),
        section("volumes", &volumes),
    ];
    sections.extend(books.languages());
    sections.extend(vocabulary.sections(&postings));
    sections.extend(authors.sections(
        &books,
        &people,
        &by_number(site.bios_in(translated)),
    ));
    sections.extend(compressed("details", &books.details(&owned, &machine)));
    sections
}

/// The number behind a cover key: the first twelve ISBN digits after 978, or a file id.
fn cover_number(cover: &LibraryCover) -> u32 {
    let digits = match cover.source {
        DIGAR => cover.key.as_str(),
        _ => &cover.key[3..12],
    };
    digits.parse().expect("number of a cover")
}

fn row(
    books: &Books,
    number: usize,
    (card, series, position): (u32, u32, u32),
) -> EditionRow {
    let edition = &books.editions[number];
    let book = &edition.book;
    let (cover_source, cover) = match &book.library_cover {
        _ if book.cover != 0 => (OPEN_LIBRARY_COVER, book.cover),
        Some(cover) => (cover.source, cover_number(cover)),
        None => (0, 0),
    };
    EditionRow {
        work: book.work,
        group: books.group_of[number],
        card,
        series,
        position,
        cover,
        readers: edition.counts.readers,
        ratings: edition.counts.ratings,
        popularity: edition.popularity as f32,
        year: book.year as u16,
        language: edition.language as u8,
        rating: (edition.counts.rating * 20.0).round() as u8,
        editions: edition.counts.editions as u8,
        cover_source,
        is_companion: u8::from(book.is_companion()),
        unused: 0,
    }
}

#[cfg(test)]
mod tests;
