use crate::{
    mapping::{Column, Mapping},
    words::{hash, words},
};
use bytemuck::{Pod, Zeroable};
use serde::Deserialize;
use std::{
    cell::RefCell, collections::HashMap, fs, io, ops::Range, path::Path, sync::Arc,
};
use zstd::zstd_safe::{DCtx, DDict, get_frame_content_size};

const MAGIC: &[u8] = b"SHWB";
const VERSION: u32 = 3;
const NAME_BYTES: usize = 24;
const ENTRY_BYTES: usize = 40;
pub const COVERED: u16 = 1 << 15;
pub const POPULAR: usize = 2500;
const HASH_SPREAD: usize = 8192;

#[derive(Deserialize)]
struct Index {
    size: usize,
    parts: Vec<String>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Edition {
    pub work: u32,
    pub group: u32,
    card: u32,
    series: u32,
    pub position: u32,
    pub cover: u32,
    pub readers: u32,
    pub ratings: u32,
    pub popularity: f32,
    pub year: u16,
    pub language: u8,
    rating: u8,
    pub editions: u8,
    pub cover_source: u8,
    is_companion: u8,
    unused: u8,
}

impl Edition {
    pub fn rating(&self) -> f64 {
        f64::from(self.rating) / 20.0
    }

    pub fn series(&self) -> Option<u32> {
        self.series.checked_sub(1)
    }

    pub fn has_cover(&self) -> bool {
        self.cover_source != 0
    }

    pub fn is_companion(&self) -> bool {
        self.is_companion == 1
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Author {
    pub number: u32,
    credit: u32,
    pub born: u32,
    pub died: u32,
    works: u32,
    unused: u32,
    languages: u64,
}

pub struct Card<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    pub tags: &'a [u8],
    pub credits: Vec<u32>,
}

/// The numbers of the words of a book, as the search compares them.
#[derive(Default)]
pub struct CardWords {
    pub title: Vec<u32>,
    pub main_title: usize,
    pub alternate: Vec<u32>,
    pub main_alternate: usize,
    pub subtitle: Vec<u32>,
    pub series: Vec<u32>,
    pub authors: Vec<u32>,
}

#[derive(Default)]
pub struct Details {
    pub translated: bool,
    pub description: String,
    pub isbns: Vec<u32>,
    pub machine_titles: Vec<(String, String)>,
    pub descriptions: Vec<(String, String)>,
    pub identifiers: Vec<String>,
    pub titles: Vec<(String, String)>,
    pub translators: Vec<String>,
    pub original_title: String,
    pub printings: Vec<Printing>,
    pub contributors: Vec<(String, String)>,
}

pub struct Printing {
    pub year: u32,
    pub publisher: String,
    pub isbn: String,
    pub formats: u8,
    pub identifier: String,
    pub cover: u32,
    pub language: String,
    pub price: String,
}

#[derive(Default)]
pub struct Person {
    pub bio_language: String,
    pub bio: String,
    pub names: Vec<String>,
    pub identifiers: Vec<String>,
    pub translated_bios: Vec<(String, String)>,
}

pub struct Tag {
    number: u32,
    pub slug: String,
    pub label: String,
    pub category: String,
    pub works: u32,
    pub weight: f32,
}

pub struct Language {
    pub code: String,
    pub tags: Vec<Tag>,
    /// The tags of its most read editions, most read first.
    pub popular_tags: Vec<Vec<u8>>,
}

/// Lists of items one behind the other, with the start of each.
struct Lists<T> {
    starts: Column<u32>,
    items: Column<T>,
}

impl<T: Pod> Lists<T> {
    fn get(&self, index: u32) -> &[T] {
        let index = index as usize;
        &self.items[self.starts[index] as usize..self.starts[index + 1] as usize]
    }
}

thread_local! {
    static DECOMPRESSOR: RefCell<DCtx<'static>> = RefCell::new(DCtx::create());
}

struct Records {
    records: Lists<u8>,
    dictionary: DDict<'static>,
}

impl Records {
    fn read<T: Default>(&self, index: u32, decode: fn(&mut Cursor) -> T) -> T {
        let compressed = self.records.get(index);
        if compressed.is_empty() {
            return T::default();
        }
        let size = get_frame_content_size(compressed).ok().flatten();
        let mut record = Vec::with_capacity(size.expect("record with a size") as usize);
        DECOMPRESSOR.with_borrow_mut(|context| {
            let done =
                context.decompress_using_ddict(&mut record, compressed, &self.dictionary);
            done.expect("valid record")
        });
        decode(&mut Cursor(&record))
    }
}

/// The website database that `builder web` writes, mapped into memory.
pub struct Books {
    pub languages: Vec<Language>,
    pub editions: Column<Edition>,
    cards: Column<u8>,
    listed: Lists<u32>,
    listed_years: Column<u16>,
    tagged: Lists<u32>,
    group_ids: Column<u32>,
    members: Lists<u32>,
    ids: Column<[u32; 2]>,
    isbns: Column<[u32; 2]>,
    credit_authors: Column<u32>,
    credits: Lists<u8>,
    series: Lists<u8>,
    volumes: Lists<[u32; 2]>,
    authors: Column<Author>,
    author_works: Column<u32>,
    author_ids: Column<[u32; 2]>,
    credit_hashes: Column<[u32; 2]>,
    people: Records,
    details: Records,
    pub terms: Terms,
}

pub struct Terms {
    texts: Lists<u8>,
    postings: Lists<u32>,
    prefixes: Column<[u32; 3]>,
    prefix_matches: Column<u32>,
    typos: Column<[u32; 2]>,
}

struct Sections {
    mapping: Arc<Mapping>,
    ranges: HashMap<String, Range<usize>>,
}

impl Sections {
    fn read(mapping: Mapping) -> Option<Sections> {
        let number = |at: usize| {
            Some(u64::from_le_bytes(mapping.get(at..at + 8)?.try_into().ok()?) as usize)
        };
        let word = |at: usize| Some(number(at)? & 0xffff_ffff);
        if mapping.get(..4)? != MAGIC || word(4)? != VERSION as usize {
            return None;
        }
        let sections = (0..word(8)?).map(|index| {
            let entry = 12 + index * ENTRY_BYTES;
            let name = str::from_utf8(mapping.get(entry..entry + NAME_BYTES)?).ok()?;
            let start = number(entry + NAME_BYTES)?;
            let end = start.checked_add(number(entry + NAME_BYTES + 8)?)?;
            mapping.get(start..end)?;
            Some((name.trim_end_matches('\0').to_string(), start..end))
        });
        let ranges = sections.collect::<Option<_>>()?;
        Some(Sections { mapping: Arc::new(mapping), ranges })
    }

    fn column<T: Pod>(&self, name: &str) -> Option<Column<T>> {
        Column::new(self.mapping.clone(), self.ranges.get(name)?.clone())
    }

    fn lists<T: Pod>(&self, starts: &str, items: &str) -> Option<Lists<T>> {
        let lists =
            Lists { starts: self.column(starts)?, items: self.column::<T>(items)? };
        (*lists.starts.last()? as usize == lists.items.len()).then_some(lists)
    }

    fn records(&self, name: &str) -> Option<Records> {
        let dictionary = self.column::<u8>(&format!("{name}_dictionary"))?;
        Some(Records {
            records: self.lists(&format!("{name}_starts"), name)?,
            dictionary: DDict::create(&dictionary),
        })
    }

    fn languages(&self) -> Option<Vec<Language>> {
        let meta = self.column::<u8>("meta")?;
        let meta = str::from_utf8(&meta).ok()?.lines();
        let codes = meta.filter_map(|line| line.strip_prefix("languages=")).next()?;
        let listed = self.lists::<u32>("listed_starts", "listed")?;
        let tags = self.lists::<u8>("tag_starts", "tags")?;
        let (cards, editions) =
            (self.column("cards")?, self.column::<Edition>("editions")?);
        let mut languages = Vec::new();
        let mut number = 0;
        for (code, index) in codes.split(',').zip(0..) {
            let popular = listed.get(index).iter().take(POPULAR);
            let popular = popular.map(|&edition| &editions[edition as usize]);
            let tags = read_tags(Cursor(tags.get(index)), number);
            number += tags.len() as u32;
            languages.push(Language {
                code: code.to_string(),
                tags,
                popular_tags: popular
                    .map(|edition| read_card(&cards, edition).tags.to_vec())
                    .collect(),
            });
        }
        Some(languages)
    }
}

fn read_tags(mut bytes: Cursor, first: u32) -> Vec<Tag> {
    let mut tags = Vec::new();
    while !bytes.0.is_empty() {
        tags.push(Tag {
            number: first + tags.len() as u32,
            slug: bytes.text().to_string(),
            label: bytes.text().to_string(),
            category: bytes.text().to_string(),
            works: bytes.number(),
            weight: f32::from_le_bytes(bytes.take(4).try_into().expect("four bytes")),
        });
    }
    tags
}

impl Books {
    /// Opens the database in `directory`; `books.json` is the last file of an upload.
    pub fn open(directory: &Path) -> io::Result<Books> {
        let index: Index =
            serde_json::from_slice(&fs::read(directory.join("books.json"))?)?;
        let parts: Vec<_> = index.parts.iter().map(|name| directory.join(name)).collect();
        let mapping = Mapping::open(&parts)?;
        if mapping.len() != index.size {
            return Err(io::Error::other("the parts do not have the listed size"));
        }
        let broken = || io::Error::other("not a website database of this version");
        let sections = Sections::read(mapping).ok_or_else(broken)?;
        Books::from_sections(&sections).ok_or_else(broken)
    }

    fn from_sections(sections: &Sections) -> Option<Books> {
        Some(Books {
            languages: sections.languages()?,
            editions: sections.column("editions")?,
            cards: sections.column("cards")?,
            listed: sections.lists("listed_starts", "listed")?,
            listed_years: sections.column("listed_years")?,
            tagged: sections.lists("tagged_starts", "tagged")?,
            group_ids: sections.column("groups")?,
            members: sections.lists("member_starts", "members")?,
            ids: sections.column("ids")?,
            isbns: sections.column("isbns")?,
            credit_authors: sections.column("credit_authors")?,
            credits: sections.lists("credit_starts", "credits")?,
            series: sections.lists("series_starts", "series")?,
            volumes: sections.lists("volume_starts", "volumes")?,
            authors: sections.column("authors")?,
            author_works: sections.column("author_works")?,
            author_ids: sections.column("author_ids")?,
            credit_hashes: sections.column("credit_hashes")?,
            people: sections.records("people")?,
            details: sections.records("details")?,
            terms: Terms {
                texts: sections.lists("term_starts", "terms")?,
                postings: sections.lists("posting_starts", "postings")?,
                prefixes: sections.column("prefixes")?,
                prefix_matches: sections.column("prefix_matches")?,
                typos: sections.column("typos")?,
            },
        })
    }

    pub fn language(&self, code: &str) -> Option<u8> {
        let found = self.languages.iter().position(|language| language.code == code);
        found.map(|index| index as u8)
    }

    pub fn code(&self, language: u8) -> &str {
        &self.languages[usize::from(language)].code
    }

    pub fn edition(&self, number: u32) -> &Edition {
        &self.editions[number as usize]
    }

    pub fn id(&self, group: u32) -> u32 {
        self.group_ids[group as usize]
    }

    /// The book with this id, or with an id it had before.
    pub fn group(&self, id: u32) -> Option<u32> {
        find(&self.ids, id)
    }

    /// The editions of a book, at most one per language, in the order of languages.
    pub fn members(&self, group: u32) -> &[u32] {
        self.members.get(group)
    }

    pub fn member(&self, group: u32, language: u8) -> Option<u32> {
        let members = self.members(group).iter().copied();
        members.into_iter().find(|&number| self.edition(number).language == language)
    }

    /// The edition to show for a book: in the wanted language if there is one.
    pub fn shown(&self, group: u32, wanted: Option<u8>) -> u32 {
        let wanted = wanted.and_then(|language| self.member(group, language));
        wanted.unwrap_or_else(|| self.members(group)[0])
    }

    /// All editions of a language, most read first.
    pub fn listed(&self, language: u8) -> &[u32] {
        self.listed.get(language.into())
    }

    /// Per edition of `listed` its year, 0 if unknown, and a mark if it has a cover.
    pub fn years(&self, language: u8) -> &[u16] {
        let start = self.listed.starts[usize::from(language)] as usize;
        &self.listed_years[start..start + self.listed(language).len()]
    }

    /// The places in `listed` of the editions with a tag.
    pub fn tagged(&self, tag: &Tag) -> &[u32] {
        self.tagged.get(tag.number)
    }

    pub fn isbn(&self, key: u32) -> Option<u32> {
        find(&self.isbns, key)
    }

    pub fn card(&self, edition: &Edition) -> Card<'_> {
        read_card(&self.cards, edition)
    }

    pub fn read_words(&self, edition: &Edition, words: &mut CardWords) {
        let mut bytes = Cursor(&self.cards[edition.card as usize..]);
        bytes.numbers_into(&mut words.title);
        words.main_title = bytes.number() as usize;
        bytes.numbers_into(&mut words.alternate);
        words.main_alternate = bytes.number() as usize;
        bytes.numbers_into(&mut words.subtitle);
        words.series.clear();
        if let Some(series) = edition.series() {
            Cursor(self.series.get(series)).numbers_into(&mut words.series);
        }
        words.authors.clear();
        for _ in 0..bytes.number() {
            let mut credit = Cursor(self.credits.get(bytes.number()));
            let count = credit.number();
            words.authors.extend((0..count).map(|_| credit.number()));
        }
    }

    pub fn details(&self, number: u32) -> Details {
        self.details.read(number, |bytes| read_details(bytes, true))
    }

    /// The details without the printings, which are most of them.
    pub fn outline(&self, number: u32) -> Details {
        self.details.read(number, |bytes| read_details(bytes, false))
    }

    pub fn credit_name(&self, credit: u32) -> &str {
        let mut bytes = Cursor(self.credits.get(credit));
        bytes.skip_numbers();
        bytes.text()
    }

    pub fn credit_author(&self, credit: u32) -> u32 {
        self.credit_authors[credit as usize]
    }

    pub fn series_name(&self, series: u32) -> &str {
        let mut bytes = Cursor(self.series.get(series));
        bytes.skip_numbers();
        bytes.text()
    }

    /// The volumes of a series as `[position, book]`.
    pub fn volumes(&self, series: u32) -> &[[u32; 2]] {
        self.volumes.get(series)
    }

    pub fn author_of_number(&self, number: u32) -> Option<u32> {
        find(&self.author_ids, number)
    }

    /// The most read author with this name.
    pub fn author_of_name(&self, name: &str) -> Option<u32> {
        let name = words(name);
        let credits = hashed(&self.credit_hashes, hash(&name.join(" ")));
        let credits = credits.filter(|&credit| words(self.credit_name(credit)) == name);
        let authors = credits.map(|credit| self.credit_author(credit));
        authors.min_by_key(|&author| self.members(self.author_works(author)[0])[0])
    }

    pub fn author(&self, index: u32) -> &Author {
        &self.authors[index as usize]
    }

    /// The books of an author, most read first.
    pub fn author_works(&self, index: u32) -> &[u32] {
        let [author, next] = [index, index + 1].map(|index| self.author(index).works);
        &self.author_works[author as usize..next as usize]
    }

    pub fn author_languages(&self, index: u32) -> impl Iterator<Item = u8> {
        let languages = self.author(index).languages;
        (0..64).filter(move |language| languages >> language & 1 == 1)
    }

    pub fn author_name(&self, index: u32, wanted: Option<u8>) -> &str {
        let wanted = wanted.filter(|&language| {
            self.author_languages(index).any(|known| known == language)
        });
        let credited = wanted.and_then(|language| {
            let works = self.author_works(index).iter();
            let edition =
                works.filter_map(|&group| self.member(group, language)).next()?;
            let credits = self.card(self.edition(edition)).credits;
            credits.into_iter().find(|&credit| self.credit_author(credit) == index)
        });
        self.credit_name(credited.unwrap_or(self.author(index).credit))
    }

    pub fn person(&self, index: u32) -> Person {
        self.people.read(index, |bytes| Person {
            bio_language: bytes.text().to_string(),
            bio: bytes.text().to_string(),
            names: bytes.texts(),
            identifiers: bytes.texts(),
            translated_bios: bytes.pairs(),
        })
    }
}

impl Terms {
    pub fn text(&self, term: u32) -> &str {
        str::from_utf8(self.texts.get(term)).unwrap_or_default()
    }

    fn count(&self) -> u32 {
        self.texts.starts.len() as u32 - 1
    }

    /// The first term that does not fulfil `is_before`.
    fn boundary(&self, is_before: impl Fn(&[u8]) -> bool) -> u32 {
        let (mut low, mut high) = (0, self.count());
        while low < high {
            let middle = low.midpoint(high);
            match is_before(self.texts.get(middle)) {
                true => low = middle + 1,
                false => high = middle,
            }
        }
        low
    }

    pub fn find(&self, word: &str) -> Option<u32> {
        let term = self.boundary(|text| text < word.as_bytes());
        (term < self.count() && self.text(term) == word).then_some(term)
    }

    pub fn starting_with(&self, prefix: &str) -> Range<u32> {
        let prefix = prefix.as_bytes();
        let first = self.boundary(|text| text < prefix);
        first..self.boundary(|text| text < prefix || text.starts_with(prefix))
    }

    /// The editions with a term, most popular first.
    pub fn postings(&self, term: u32) -> &[u32] {
        self.postings.get(term)
    }

    /// The editions with any of the terms, term by term.
    pub fn postings_of(&self, terms: &Range<u32>) -> &[u32] {
        let [start, end] = [terms.start, terms.end]
            .map(|term| self.postings.starts[term as usize] as usize);
        &self.postings.items[start..end]
    }

    /// The most popular editions with any of the terms, if the prefix is a common one.
    pub fn common_prefix(&self, terms: &Range<u32>) -> Option<&[u32]> {
        let key = |row: &[u32; 3]| (row[0], std::cmp::Reverse(row[1]));
        let wanted = (terms.start, std::cmp::Reverse(terms.end));
        let row = self.prefixes.binary_search_by_key(&wanted, key).ok()?;
        let [start, end] = [row, row + 1].map(|row| self.prefixes[row][2] as usize);
        Some(&self.prefix_matches[start..end])
    }

    pub fn typos(&self, hash: u32) -> impl Iterator<Item = u32> {
        hashed(&self.typos, hash)
    }
}

/// The values of a hash in pairs sorted by hash. Hashes are spread evenly, so the place
/// of one is almost known.
fn hashed(pairs: &[[u32; 2]], hash: u32) -> impl Iterator<Item = u32> {
    let guess = ((u64::from(hash) * pairs.len() as u64) >> 32) as usize;
    let start = guess.saturating_sub(HASH_SPREAD);
    let end = pairs.len().min(guess + HASH_SPREAD);
    let is_inside = start < end
        && (start == 0 || pairs[start][0] < hash)
        && (end == pairs.len() || pairs[end][0] > hash);
    let range = if is_inside { start..end } else { 0..pairs.len() };
    let first = range.start + pairs[range].partition_point(|&[known, _]| known < hash);
    let found = pairs[first..].iter().take_while(move |pair| pair[0] == hash);
    found.map(|pair| pair[1])
}

fn read_card<'a>(cards: &'a [u8], edition: &Edition) -> Card<'a> {
    let mut bytes = Cursor(&cards[edition.card as usize..]);
    for _ in 0..2 {
        bytes.skip_numbers();
        bytes.number();
    }
    bytes.skip_numbers();
    let credits = bytes.numbers();
    let count = bytes.number() as usize;
    let tags = bytes.take(count);
    Card { credits, tags, title: bytes.text(), subtitle: bytes.text() }
}

fn find(pairs: &[[u32; 2]], key: u32) -> Option<u32> {
    let index = pairs.binary_search_by_key(&key, |pair| pair[0]).ok()?;
    Some(pairs[index][1])
}

fn read_details(bytes: &mut Cursor, with_printings: bool) -> Details {
    Details {
        translated: bytes.take(1) == [1],
        description: bytes.text().to_string(),
        isbns: bytes.numbers(),
        machine_titles: bytes.pairs(),
        descriptions: bytes.pairs(),
        identifiers: bytes.texts(),
        titles: bytes.pairs(),
        translators: bytes.texts(),
        original_title: bytes.text().to_string(),
        printings: read_printings(bytes, with_printings),
        contributors: bytes.pairs(),
    }
}

fn read_printings(bytes: &mut Cursor, is_wanted: bool) -> Vec<Printing> {
    let mut printings = Vec::new();
    for _ in 0..bytes.number() {
        let year = bytes.number();
        let [publisher, isbn] = [bytes.bytes(), bytes.bytes()];
        let formats = bytes.take(1)[0];
        let identifier = bytes.bytes();
        let cover = bytes.number();
        let [language, price] = [bytes.bytes(), bytes.bytes()];
        if is_wanted {
            printings.push(Printing {
                year,
                publisher: owned(publisher),
                isbn: owned(isbn),
                formats,
                identifier: owned(identifier),
                cover,
                language: owned(language),
                price: owned(price),
            });
        }
    }
    printings
}

fn owned(text: &[u8]) -> String {
    String::from_utf8_lossy(text).into_owned()
}

pub struct Cursor<'a>(pub &'a [u8]);

impl<'a> Cursor<'a> {
    pub fn take(&mut self, length: usize) -> &'a [u8] {
        let (taken, rest) = self.0.split_at(length);
        self.0 = rest;
        taken
    }

    pub fn number(&mut self) -> u32 {
        let mut value = 0;
        for shift in (0..35).step_by(7) {
            let byte = self.take(1)[0];
            value |= u32::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                break;
            }
        }
        value
    }

    fn numbers_into(&mut self, numbers: &mut Vec<u32>) {
        numbers.clear();
        let count = self.number();
        numbers.extend((0..count).map(|_| self.number()));
    }

    fn numbers(&mut self) -> Vec<u32> {
        let count = self.number();
        (0..count).map(|_| self.number()).collect()
    }

    fn skip_numbers(&mut self) {
        for _ in 0..self.number() {
            self.number();
        }
    }

    fn bytes(&mut self) -> &'a [u8] {
        let length = self.number() as usize;
        self.take(length)
    }

    pub fn text(&mut self) -> &'a str {
        str::from_utf8(self.bytes()).unwrap_or_default()
    }

    fn texts(&mut self) -> Vec<String> {
        let count = self.number();
        (0..count).map(|_| self.text().to_string()).collect()
    }

    fn pairs(&mut self) -> Vec<(String, String)> {
        let count = self.number();
        let pair = |_| (self.text().to_string(), self.text().to_string());
        (0..count).map(pair).collect()
    }
}
