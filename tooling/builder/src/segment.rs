use crate::catalog::tokenize;
use crate::dumps::Authors;
use crate::parallel;
use crate::reader::{Description, Facts, Segment};
use crate::release::Series;
use crate::tags;
use flate2::{Compress, Compression, FlushCompress, Status};
use std::collections::{BTreeMap, HashMap};
use std::ops::RangeInclusive;

const MAGIC: &[u8; 4] = b"SHLF";
pub const VERSION: u32 = 2;
const NAME_BYTES: usize = 16;
const RECORDS_PER_BLOCK: usize = 32;
const TERMS_PER_BLOCK: usize = 16;
const RANKS_PER_BLOCK: usize = 4096;
const ISBNS_PER_BLOCK: usize = 512;
const COVERS_PER_BLOCK: usize = 512;
const DICTIONARY_BYTES: usize = 1 << 15;
const DICTIONARY_SAMPLES: usize = 6000;
const DESCRIPTION_BLOCK_BYTES: usize = 9000;
const COMPLETION_LENGTHS: RangeInclusive<usize> = 2..=4;
const COMPLETION_THRESHOLD: usize = 48;
const COMPLETION_LIMIT: usize = 12;
const YEAR_EPOCH: u32 = 1400;
const SEPARATOR: &str = "\u{1f}";

#[derive(Clone, Copy)]
pub struct Work<'a> {
    pub id: u32,
    pub title: &'a str,
    pub subtitle: &'a str,
    pub alternate: &'a str,
    pub authors: &'a [u32],
    pub year: u16,
    pub cover: u32,
    pub tags: &'a [u8],
    pub themes: &'a [(u16, u8)],
    pub series: Option<(&'a Series, u16)>,
    pub description: &'a str,
    pub translated: bool,
    pub isbns: &'a [u32],
    pub library_cover: Option<(u8, u32)>,
}

pub struct Meta<'a> {
    pub language: usize,
    pub pack: &'a str,
    pub month: &'a str,
    pub base: &'a str,
}

pub struct Popularity {
    pub id: u32,
    pub score: f32,
    pub readers: u32,
    pub ratings: u16,
    pub mean_rating: f32,
    pub editions: u16,
}

pub(crate) fn put_u32(buffer: &mut Vec<u8>, value: u32) {
    buffer.extend_from_slice(&value.to_le_bytes());
}

pub(crate) fn put_varint(buffer: &mut Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        buffer.push(value as u8 | 0x80);
        value >>= 7;
    }
    buffer.push(value as u8);
}

pub(crate) fn put_text(buffer: &mut Vec<u8>, text: &str) {
    put_varint(buffer, text.len() as u32);
    buffer.extend_from_slice(text.as_bytes());
}

fn postings(ascending: &[u32]) -> Vec<u8> {
    let mut buffer = Vec::with_capacity(ascending.len() + 4);
    let mut previous = 0;
    for &value in ascending {
        put_varint(&mut buffer, value - previous);
        previous = value;
    }
    buffer
}

fn raw_u32s(values: impl Iterator<Item = u32>) -> Vec<u8> {
    values.flat_map(u32::to_le_bytes).collect()
}

fn offset_table(chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut table = Vec::new();
    put_u32(&mut table, chunks.len() as u32);
    put_u32(&mut table, 0);
    let mut offset = 0;
    for chunk in chunks {
        offset += chunk.len() as u32;
        put_u32(&mut table, offset);
    }
    chunks.iter().for_each(|chunk| table.extend_from_slice(chunk));
    table
}

pub(crate) fn deflate(raw: &[u8], dictionary: &[u8]) -> Vec<u8> {
    let mut compressor = Compress::new(Compression::best(), false);
    if !dictionary.is_empty() {
        compressor.set_dictionary(dictionary).expect("set dictionary");
    }
    let mut compressed = Vec::with_capacity(raw.len() + raw.len() / 8 + 64);
    let status = compressor.compress_vec(raw, &mut compressed, FlushCompress::Finish);
    assert_eq!(status.expect("deflate"), Status::StreamEnd, "deflate output truncated");
    compressed
}

fn dictionary(samples: &[Vec<u8>]) -> Vec<u8> {
    let stride = (samples.len() / DICTIONARY_SAMPLES).max(1);
    let mut dictionary = Vec::with_capacity(DICTIONARY_BYTES);
    for sample in samples.iter().step_by(stride) {
        if dictionary.len() + sample.len() > DICTIONARY_BYTES {
            break;
        }
        dictionary.extend_from_slice(sample);
    }
    dictionary
}

pub(crate) fn indexed_blocks(firsts: &[u32], blocks: &[Vec<u8>]) -> Vec<u8> {
    let mut section = Vec::new();
    put_u32(&mut section, blocks.len() as u32);
    firsts.iter().for_each(|&first| put_u32(&mut section, first));
    section.extend(offset_table(blocks));
    section
}

fn record_blocks(records: &[Vec<u8>], dictionary: &[u8]) -> Vec<u8> {
    let blocks: Vec<&[Vec<u8>]> = records.chunks(RECORDS_PER_BLOCK).collect();
    let blocks = parallel::map(&blocks, |block| {
        let mut raw = Vec::new();
        for record in *block {
            put_varint(&mut raw, record.len() as u32);
            raw.extend_from_slice(record);
        }
        deflate(&raw, dictionary)
    });
    offset_table(&blocks)
}

fn assemble(sections: Vec<(&str, Vec<u8>)>) -> Vec<u8> {
    assemble_file(MAGIC, VERSION, sections)
}

pub(crate) fn assemble_file(
    magic: &[u8; 4],
    version: u32,
    sections: Vec<(&str, Vec<u8>)>,
) -> Vec<u8> {
    let mut file = Vec::new();
    file.extend_from_slice(magic);
    put_u32(&mut file, version);
    put_u32(&mut file, sections.len() as u32);
    let mut offset = (12 + sections.len() * (NAME_BYTES + 8)) as u32;
    for (name, bytes) in &sections {
        let mut padded = [0u8; NAME_BYTES];
        padded[..name.len()].copy_from_slice(name.as_bytes());
        file.extend_from_slice(&padded);
        put_u32(&mut file, offset);
        put_u32(&mut file, bytes.len() as u32);
        offset += bytes.len() as u32;
    }
    sections.into_iter().for_each(|(_, bytes)| file.extend(bytes));
    file
}

fn heads(work: &Work) -> Vec<u8> {
    let fields = [work.title, work.subtitle, work.alternate];
    let used =
        fields.iter().rposition(|field| !field.is_empty()).map_or(1, |last| last + 1);
    fields[..used].join(SEPARATOR).into_bytes()
}

fn facts(work: &Work, author_slots: &[u32], series_slot: Option<u32>) -> Vec<u8> {
    fact_record(&Facts {
        authors: author_slots.to_vec(),
        year: u32::from(work.year),
        cover: work.cover,
        tags: work.tags.to_vec(),
        series: series_slot.map(|slot| slot as usize),
        position: work.series.map_or(0, |(_, order)| u32::from(order)),
        themes: tags::chosen_themes(work.tags, work.themes),
    })
}

fn fact_record(facts: &Facts) -> Vec<u8> {
    let mut record = Vec::with_capacity(24 + facts.tags.len());
    put_varint(&mut record, facts.authors.len() as u32);
    facts.authors.iter().for_each(|&slot| put_varint(&mut record, slot));
    put_varint(&mut record, facts.year.saturating_sub(YEAR_EPOCH));
    put_varint(&mut record, facts.cover);
    put_varint(&mut record, facts.tags.len() as u32);
    record.extend_from_slice(&facts.tags);
    put_varint(&mut record, facts.series.map_or(0, |slot| slot as u32 + 1));
    put_varint(&mut record, facts.position);
    if !facts.themes.is_empty() {
        put_varint(&mut record, facts.themes.len() as u32);
        facts.themes.iter().for_each(|&theme| put_varint(&mut record, u32::from(theme)));
    }
    record
}

pub fn content_hash(work: &Work, authors: &Authors) -> u64 {
    let mut bytes = heads(work);
    let names = work.authors.iter().filter_map(|&id| authors.get(id));
    names.for_each(|author| put_text(&mut bytes, author.name));
    bytes.extend(facts(work, work.authors, None));
    if let Some((series, _)) = work.series {
        put_text(&mut bytes, &series.name);
        series.members.iter().for_each(|&member| put_u32(&mut bytes, member));
    }
    put_text(&mut bytes, work.description);
    bytes.push(u8::from(work.translated));
    work.isbns.iter().for_each(|&isbn| put_u32(&mut bytes, isbn));
    if let Some((source, isbn)) = work.library_cover {
        bytes.push(source);
        put_u32(&mut bytes, isbn);
    }
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

#[derive(Default)]
struct Postings {
    titles: Vec<u32>,
    authors: Vec<u32>,
}

fn push_unique(list: &mut Vec<u32>, value: u32) {
    if list.last() != Some(&value) {
        list.push(value);
    }
}

fn collect_terms(
    works: &[Work],
    author_order: &[u32],
    authors: &Authors,
) -> BTreeMap<String, Postings> {
    let mut terms: BTreeMap<String, Postings> = BTreeMap::new();
    for (index, work) in works.iter().enumerate() {
        let series = work.series.map_or("", |(series, _)| series.name.as_str());
        let text = [work.title, work.alternate, series];
        for token in text.into_iter().flat_map(tokenize) {
            push_unique(&mut terms.entry(token).or_default().titles, index as u32);
        }
    }
    for (slot, &id) in author_order.iter().enumerate() {
        let Some(author) = authors.get(id) else {
            continue;
        };
        for token in tokenize(author.name) {
            push_unique(&mut terms.entry(token).or_default().authors, slot as u32);
        }
    }
    terms
}

fn shared_prefix(left: &str, right: &str) -> usize {
    let common = left.bytes().zip(right.bytes()).take_while(|(a, b)| a == b).count();
    (0..=common).rev().find(|&length| right.is_char_boundary(length)).unwrap_or(0)
}

fn term_blocks(terms: &BTreeMap<String, Postings>, with_postings: bool) -> Vec<u8> {
    let entries: Vec<(&String, &Postings)> = terms.iter().collect();
    let blocks: Vec<Vec<u8>> = entries
        .chunks(TERMS_PER_BLOCK)
        .map(|block| {
            let mut raw = Vec::new();
            let mut previous = "";
            for (text, lists) in block {
                let shared = shared_prefix(previous, text);
                put_varint(&mut raw, shared as u32);
                put_text(&mut raw, &text[shared..]);
                put_varint(&mut raw, lists.titles.len() as u32);
                put_varint(&mut raw, lists.authors.len() as u32);
                if with_postings {
                    let (titles, authors) =
                        (postings(&lists.titles), postings(&lists.authors));
                    put_varint(&mut raw, titles.len() as u32);
                    put_varint(&mut raw, authors.len() as u32);
                    raw.extend(titles);
                    raw.extend(authors);
                }
                previous = text;
            }
            raw
        })
        .collect();
    offset_table(&blocks)
}

fn trigrams(term: &str) -> Vec<String> {
    let characters: Vec<char> = format!("${term}$").chars().collect();
    characters.windows(3).map(|window| window.iter().collect()).collect()
}

fn gram_section(terms: &BTreeMap<String, Postings>) -> Vec<u8> {
    let mut grams: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for (id, (text, lists)) in terms.iter().enumerate() {
        if lists.titles.len() + lists.authors.len() < 2 || text.len() < 3 {
            continue;
        }
        for gram in trigrams(text) {
            push_unique(grams.entry(gram).or_default(), id as u32);
        }
    }
    let records: Vec<Vec<u8>> = grams
        .iter()
        .map(|(gram, ids)| {
            let mut record = Vec::new();
            put_text(&mut record, gram);
            record.extend(postings(ids));
            record
        })
        .collect();
    offset_table(&records)
}

fn completion_section(terms: &BTreeMap<String, Postings>) -> Vec<u8> {
    let mut by_prefix: BTreeMap<&str, Vec<(usize, u32)>> = BTreeMap::new();
    for (id, (text, lists)) in terms.iter().enumerate() {
        let frequency = lists.titles.len() + lists.authors.len();
        for length in COMPLETION_LENGTHS.filter(|&length| length < text.len()) {
            if text.is_char_boundary(length) {
                by_prefix
                    .entry(&text[..length])
                    .or_default()
                    .push((frequency, id as u32));
            }
        }
    }
    let records: Vec<Vec<u8>> = by_prefix
        .into_iter()
        .filter(|(_, candidates)| candidates.len() > COMPLETION_THRESHOLD)
        .map(|(prefix, mut candidates)| {
            candidates.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            let mut record = Vec::new();
            put_text(&mut record, prefix);
            put_varint(&mut record, COMPLETION_LIMIT as u32);
            let chosen = candidates.iter().take(COMPLETION_LIMIT);
            chosen.for_each(|&(_, id)| put_varint(&mut record, id));
            record
        })
        .collect();
    offset_table(&records)
}

fn description_section(descriptions: &[(&str, bool)], dictionary: &[u8]) -> Vec<u8> {
    let mut firsts = Vec::new();
    let mut blocks = Vec::new();
    let mut raw = Vec::new();
    let described =
        descriptions.iter().enumerate().filter(|(_, (text, _))| !text.is_empty());
    for (index, &(text, translated)) in described {
        if raw.is_empty() {
            firsts.push(index as u32);
        }
        let offset = index as u32 - firsts.last().expect("block started");
        put_varint(&mut raw, offset << 1 | u32::from(translated));
        put_text(&mut raw, text);
        if raw.len() >= DESCRIPTION_BLOCK_BYTES {
            blocks.push(std::mem::take(&mut raw));
        }
    }
    if !raw.is_empty() {
        blocks.push(raw);
    }
    let blocks = parallel::map(&blocks, |raw| deflate(raw, dictionary));
    indexed_blocks(&firsts, &blocks)
}

fn isbn_block(block: &[(u32, u32)]) -> Vec<u8> {
    let mut raw = Vec::new();
    let mut previous = block[0].0;
    for &(isbn, local) in block {
        put_varint(&mut raw, isbn - previous);
        put_varint(&mut raw, local);
        previous = isbn;
    }
    deflate(&raw, &[])
}

fn isbn_section(works: &[Work]) -> Vec<u8> {
    let mut locals: BTreeMap<u32, u32> = BTreeMap::new();
    for (index, work) in works.iter().enumerate() {
        for &isbn in work.isbns {
            locals.entry(isbn).or_insert(index as u32);
        }
    }
    let rows: Vec<(u32, u32)> = locals.into_iter().collect();
    let blocks: Vec<&[(u32, u32)]> = rows.chunks(ISBNS_PER_BLOCK).collect();
    let firsts: Vec<u32> = blocks.iter().map(|block| block[0].0).collect();
    let compressed: Vec<Vec<u8>> = blocks.iter().map(|block| isbn_block(block)).collect();
    indexed_blocks(&firsts, &compressed)
}

fn cover_block(block: &[(u32, u8, u32)]) -> Vec<u8> {
    let mut raw = Vec::new();
    let mut previous = block[0].0;
    for &(local, source, isbn) in block {
        put_varint(&mut raw, local - previous);
        raw.push(source);
        put_varint(&mut raw, isbn);
        previous = local;
    }
    deflate(&raw, &[])
}

fn library_cover_section(works: &[Work]) -> Option<Vec<u8>> {
    let rows: Vec<(u32, u8, u32)> = works
        .iter()
        .enumerate()
        .filter_map(|(index, work)| {
            let (source, isbn) = work.library_cover?;
            Some((index as u32, source, isbn))
        })
        .collect();
    if rows.is_empty() {
        return None;
    }
    let blocks: Vec<&[(u32, u8, u32)]> = rows.chunks(COVERS_PER_BLOCK).collect();
    let firsts: Vec<u32> = blocks.iter().map(|block| block[0].0).collect();
    let compressed: Vec<Vec<u8>> = blocks.iter().map(|rows| cover_block(rows)).collect();
    Some(indexed_blocks(&firsts, &compressed))
}

fn tag_section(works: &[Work], language: usize) -> Vec<u8> {
    let mut tagged: Vec<Vec<u32>> = vec![Vec::new(); tags::rules().len()];
    for (index, work) in works.iter().enumerate() {
        work.tags
            .iter()
            .for_each(|&tag| push_unique(&mut tagged[tag as usize], index as u32));
    }
    tag_table(tags::rules(), &tagged, language)
}

fn theme_section(chosen: &[Vec<u16>], language: usize) -> Vec<u8> {
    let mut tagged: Vec<Vec<u32>> = vec![Vec::new(); tags::themes().len()];
    for (index, themes) in chosen.iter().enumerate() {
        for &theme in themes {
            tagged[theme as usize].push(index as u32);
        }
    }
    tag_table(tags::themes(), &tagged, language)
}

fn tag_table(rules: &[tags::Rule], tagged: &[Vec<u32>], language: usize) -> Vec<u8> {
    let records: Vec<Vec<u8>> = rules
        .iter()
        .zip(tagged)
        .map(|(rule, members)| {
            let mut record = Vec::new();
            put_text(&mut record, &rule.slug);
            put_text(&mut record, &rule.labels[crate::LANGUAGES[language]]);
            put_text(&mut record, rule.category.name());
            put_varint(&mut record, members.len() as u32);
            record.extend(postings(members));
            record
        })
        .collect();
    offset_table(&records)
}

fn author_section(
    works: &[Work],
    order: &[u32],
    slots: &HashMap<u32, u32>,
    authors: &Authors,
) -> Vec<u8> {
    let mut written: Vec<Vec<u32>> = vec![Vec::new(); order.len()];
    for (index, work) in works.iter().enumerate() {
        for id in work.authors {
            push_unique(&mut written[slots[id] as usize], index as u32);
        }
    }
    let records: Vec<Vec<u8>> = order
        .iter()
        .zip(&written)
        .map(|(&id, members)| {
            let author = authors.get(id);
            let mut record = Vec::new();
            put_varint(&mut record, id);
            put_varint(
                &mut record,
                author.as_ref().map_or(0, |author| author.birth as u32),
            );
            put_text(&mut record, author.as_ref().map_or("", |author| author.name));
            record.extend(postings(members));
            record
        })
        .collect();
    record_blocks(&records, &[])
}

fn series_section(series: &[&Series]) -> Vec<u8> {
    let records: Vec<Vec<u8>> = series
        .iter()
        .map(|entry| {
            let mut record = Vec::new();
            put_text(&mut record, &entry.name);
            put_varint(&mut record, entry.members.len() as u32);
            entry.members.iter().for_each(|&member| put_varint(&mut record, member));
            record
        })
        .collect();
    offset_table(&records)
}

pub(crate) fn meta_section(lines: &[(&str, String)]) -> Vec<u8> {
    lines
        .iter()
        .map(|(key, value)| format!("{key}={value}\n"))
        .collect::<String>()
        .into_bytes()
}

fn author_slots(works: &[Work]) -> (Vec<u32>, HashMap<u32, u32>) {
    let mut order = Vec::new();
    let mut slots = HashMap::new();
    for &id in works.iter().flat_map(|work| work.authors) {
        slots.entry(id).or_insert_with(|| {
            order.push(id);
            order.len() as u32 - 1
        });
    }
    (order, slots)
}

fn series_slots<'a>(works: &[Work<'a>]) -> (Vec<&'a Series>, Vec<Option<u32>>) {
    let mut listed: Vec<&Series> = Vec::new();
    let mut known: HashMap<*const Series, u32> = HashMap::new();
    let slots = works
        .iter()
        .map(|work| {
            let (series, _) = work.series?;
            Some(*known.entry(series).or_insert_with(|| {
                listed.push(series);
                listed.len() as u32 - 1
            }))
        })
        .collect();
    (listed, slots)
}

pub fn segment(
    meta: &Meta,
    works: &[Work],
    tombstones: &[u32],
    authors: &Authors,
) -> Vec<u8> {
    let (order, slots) = author_slots(works);
    let (series, series_of) = series_slots(works);
    let fact_records: Vec<Vec<u8>> = works
        .iter()
        .zip(&series_of)
        .map(|(work, &series_slot)| {
            let local: Vec<u32> = work.authors.iter().map(|id| slots[id]).collect();
            facts(work, &local, series_slot)
        })
        .collect();
    let head_records: Vec<Vec<u8>> = works.iter().map(heads).collect();
    let head_dictionary = dictionary(&head_records);
    let descriptions: Vec<Vec<u8>> =
        works.iter().map(|work| work.description.as_bytes().to_vec()).collect();
    let text_dictionary = dictionary(&descriptions);
    let described: Vec<(&str, bool)> =
        works.iter().map(|work| (work.description, work.translated)).collect();
    let chosen: Vec<Vec<u16>> =
        works.iter().map(|work| tags::chosen_themes(work.tags, work.themes)).collect();
    let terms = collect_terms(works, &order, authors);
    let meta_lines = [
        ("format", VERSION.to_string()),
        ("language", crate::LANGUAGES[meta.language].to_string()),
        ("pack", meta.pack.to_string()),
        ("month", meta.month.to_string()),
        ("base", meta.base.to_string()),
        ("works", works.len().to_string()),
        ("authors", order.len().to_string()),
        ("terms", terms.len().to_string()),
        ("records_per_block", RECORDS_PER_BLOCK.to_string()),
        ("terms_per_block", TERMS_PER_BLOCK.to_string()),
    ];
    let mut sections = vec![
        ("meta", meta_section(&meta_lines)),
        ("works", raw_u32s(works.iter().map(|work| work.id))),
        ("tombstones", raw_u32s(tombstones.iter().copied())),
        ("head_dictionary", head_dictionary.clone()),
        ("text_dictionary", text_dictionary.clone()),
        ("facts", record_blocks(&fact_records, &[])),
        ("heads", record_blocks(&head_records, &head_dictionary)),
        ("authors", author_section(works, &order, &slots, authors)),
        ("tags", tag_section(works, meta.language)),
        ("themes", theme_section(&chosen, meta.language)),
        ("series", series_section(&series)),
        ("terms", term_blocks(&terms, true)),
        ("completions", completion_section(&terms)),
        ("grams", gram_section(&terms)),
        ("descriptions", description_section(&described, &text_dictionary)),
        ("isbns", isbn_section(works)),
    ];
    let covers = library_cover_section(works);
    sections.extend(covers.map(|section| ("library_covers", section)));
    assemble(sections)
}

/// The segment with new descriptions and themes; every other section is copied as is.
pub fn rewrite(
    segment: &Segment,
    descriptions: &[Option<Description>],
    themes: &[Vec<u16>],
) -> Vec<u8> {
    let language = crate::language_index(&segment.language);
    let facts: Vec<Vec<u8>> = (0..segment.work_count())
        .map(|local| Facts { themes: themes[local].clone(), ..segment.facts(local) })
        .map(|facts| fact_record(&facts))
        .collect();
    let described: Vec<(&str, bool)> = descriptions
        .iter()
        .map(|found| {
            found.as_ref().map_or(("", false), |found| (&found.text, found.translated))
        })
        .collect();
    let sections = segment
        .raw_sections()
        .into_iter()
        .map(|(name, bytes)| {
            let replaced = match name {
                "facts" => record_blocks(&facts, &[]),
                "themes" => theme_section(themes, language),
                "descriptions" => {
                    description_section(&described, segment.text_dictionary())
                }
                _ => bytes.to_vec(),
            };
            (name, replaced)
        })
        .collect();
    assemble(sections)
}

fn popularity_block(block: &[Popularity]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(block.len() * 8);
    let mut previous = block[0].id;
    for row in block {
        put_varint(&mut raw, row.id - previous);
        put_varint(&mut raw, (row.score * 10.0).round().max(0.0) as u32);
        put_varint(&mut raw, row.readers);
        put_varint(&mut raw, u32::from(row.ratings));
        raw.push((row.mean_rating * 20.0).round() as u8);
        raw.push(row.editions.min(255) as u8);
        previous = row.id;
    }
    deflate(&raw, &[])
}

fn popularity_section(rows: &[Popularity]) -> Vec<u8> {
    let blocks: Vec<&[Popularity]> = rows.chunks(RANKS_PER_BLOCK).collect();
    let firsts: Vec<u32> = blocks.iter().map(|block| block[0].id).collect();
    let compressed: Vec<Vec<u8>> =
        blocks.iter().map(|block| popularity_block(block)).collect();
    indexed_blocks(&firsts, &compressed)
}

pub fn ranks(
    language: usize,
    month: &str,
    works: &[Work],
    rows: &[Popularity],
    authors: &Authors,
    aliases: &[(u32, u32)],
) -> Vec<u8> {
    let (order, _) = author_slots(works);
    let terms = collect_terms(works, &order, authors);
    let meta_lines = [
        ("format", VERSION.to_string()),
        ("language", crate::LANGUAGES[language].to_string()),
        ("pack", "ranks".to_string()),
        ("month", month.to_string()),
        ("works", rows.len().to_string()),
        ("authors", order.len().to_string()),
        ("terms", terms.len().to_string()),
        ("terms_per_block", TERMS_PER_BLOCK.to_string()),
        ("ranks_per_block", RANKS_PER_BLOCK.to_string()),
    ];
    let mut sections = vec![
        ("meta", meta_section(&meta_lines)),
        ("popularity", popularity_section(rows)),
        ("terms", term_blocks(&terms, false)),
    ];
    if !aliases.is_empty() {
        let pairs = aliases.iter().flat_map(|&(from, to)| [from, to]);
        sections.push(("aliases", raw_u32s(pairs)));
    }
    assemble(sections)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::DeflateDecoder;
    use std::io::Read;

    fn u32_at(bytes: &[u8], offset: usize) -> usize {
        let word: [u8; 4] = bytes[offset..offset + 4].try_into().expect("4 bytes");
        u32::from_le_bytes(word) as usize
    }

    fn section<'a>(file: &'a [u8], name: &str) -> Option<&'a [u8]> {
        (0..u32_at(file, 8)).find_map(|index| {
            let entry = 12 + index * (NAME_BYTES + 8);
            let label = &file[entry..entry + NAME_BYTES];
            let label = std::str::from_utf8(label).ok()?.trim_end_matches('\0');
            let offset = u32_at(file, entry + NAME_BYTES);
            let length = u32_at(file, entry + NAME_BYTES + 4);
            (label == name).then(|| &file[offset..offset + length])
        })
    }

    fn varint(bytes: &[u8], cursor: &mut usize) -> u32 {
        let mut value = 0;
        for shift in (0..35).step_by(7) {
            let byte = bytes[*cursor];
            *cursor += 1;
            value |= u32::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                break;
            }
        }
        value
    }

    fn work(id: u32, library_cover: Option<(u8, u32)>) -> Work<'static> {
        Work {
            id,
            title: "Jetzt reicht's!",
            subtitle: "",
            alternate: "",
            authors: &[],
            year: 0,
            cover: 0,
            tags: &[],
            themes: &[],
            series: None,
            description: "",
            translated: false,
            isbns: &[],
            library_cover,
        }
    }

    fn built(works: &[Work]) -> Vec<u8> {
        let meta = Meta { language: 1, pack: "kids", month: "month", base: "month" };
        segment(&meta, works, &[], &Authors::default())
    }

    fn own_content(segment: &Segment) -> (Vec<Option<Description>>, Vec<Vec<u16>>) {
        let locals = 0..segment.work_count();
        let descriptions = locals.clone().map(|local| segment.description(local));
        let themes = locals.map(|local| segment.facts(local).themes);
        (descriptions.collect(), themes.collect())
    }

    #[test]
    fn rewrite_supplements_descriptions_and_themes() {
        let genre = [tags::tag("fantasy")];
        let described = Work {
            tags: &genre,
            themes: &[(27, 1)],
            description: "Dax kann sich in einen Fuchs verwandeln.",
            ..work(4, Some((1, 7)))
        };
        let bare = Work { tags: &genre, ..work(9, None) };
        let file = built(&[described, bare]);
        let segment = Segment::parse(file.clone()).expect("segment");
        let (mut descriptions, mut themes) = own_content(&segment);
        assert_eq!(rewrite(&segment, &descriptions, &themes), file);

        descriptions[1] = Some(Description {
            text: "Gideons Schwester will besondere Gaben.".to_string(),
            translated: true,
        });
        themes[0].push(2);
        themes[1].push(2);
        let patched =
            Segment::parse(rewrite(&segment, &descriptions, &themes)).expect("patched");
        assert_eq!(own_content(&patched), (descriptions, themes));
        assert_eq!(patched.library_cover(0), segment.library_cover(0));
        assert_eq!(patched.heads(1).title, "Jetzt reicht's!");
        assert_eq!(patched.themes[2].slug, "shapeshifters");
    }

    #[test]
    fn library_covers_round_trip() {
        let works =
            [work(4, Some((1, 375_120_527))), work(9, None), work(12, Some((1, 7)))];
        let file = built(&works);
        let covers = section(&file, "library_covers").expect("section");
        assert_eq!(u32_at(covers, 0), 1);
        assert_eq!(u32_at(covers, 4), 0);
        let blocks = 8;
        let start = blocks + 4 + 4 * 2;
        let end = start + u32_at(covers, blocks + 8);
        let mut raw = Vec::new();
        DeflateDecoder::new(&covers[start..end]).read_to_end(&mut raw).expect("inflate");
        let mut cursor = 0;
        let mut rows = Vec::new();
        let mut local = 0;
        while cursor < raw.len() {
            local += varint(&raw, &mut cursor);
            let source = raw[cursor];
            cursor += 1;
            rows.push((local, source, varint(&raw, &mut cursor)));
        }
        assert_eq!(rows, vec![(0, 1, 375_120_527), (2, 1, 7)]);
        let hashed = |work: &Work| content_hash(work, &Authors::default());
        assert_ne!(hashed(&works[0]), hashed(&work(4, None)));
    }

    #[test]
    fn series_names_searchable() {
        let series = Series { name: "Gregs Tagebuch".to_string(), members: vec![4] };
        let works = [Work { series: Some((&series, 3)), ..work(4, None) }];
        let terms = collect_terms(&works, &[], &Authors::default());
        assert!(terms.contains_key("gregs") && terms.contains_key("tagebuch"));
        assert!(terms.contains_key("jetzt"));
    }

    #[test]
    fn library_covers_absent_without_library_data() {
        let file = built(&[work(4, None)]);
        assert!(section(&file, "library_covers").is_none());
        assert!(section(&file, "isbns").is_some());
        let ranked = ranks(1, "month", &[], &[], &Authors::default(), &[]);
        assert!(section(&ranked, "aliases").is_none());
        let aliased = ranks(1, "month", &[], &[], &Authors::default(), &[(7, 3)]);
        assert_eq!(section(&aliased, "aliases"), Some(&[7, 0, 0, 0, 3, 0, 0, 0][..]));
    }

    struct Fixture {
        work: u32,
        title: &'static str,
        author: &'static str,
        subtitle: &'static str,
        series: Option<&'static str>,
        score: u32,
    }

    fn fixture(
        work: u32,
        title: &'static str,
        author: &'static str,
        score: u32,
    ) -> Fixture {
        Fixture { work, title, author, subtitle: "", series: None, score }
    }

    fn reader_catalogue(fixtures: &[Fixture]) -> crate::reader::Catalogue {
        let mut authors = Authors::default();
        let mut names: Vec<&str> =
            fixtures.iter().map(|fixture| fixture.author).collect();
        names.dedup();
        let ids: Vec<[u32; 1]> = fixtures
            .iter()
            .map(|fixture| {
                [names.iter().position(|&name| name == fixture.author).unwrap() as u32
                    + 1]
            })
            .collect();
        for (index, name) in names.iter().enumerate() {
            authors.add(index as u32 + 1, name);
        }
        let mut named: Vec<&str> =
            fixtures.iter().filter_map(|fixture| fixture.series).collect();
        named.dedup();
        let series: Vec<Series> = named
            .iter()
            .map(|&name| Series {
                name: name.to_string(),
                members: fixtures
                    .iter()
                    .filter(|fixture| fixture.series == Some(name))
                    .map(|fixture| fixture.work)
                    .collect(),
            })
            .collect();
        let works: Vec<Work> = fixtures
            .iter()
            .zip(&ids)
            .map(|(fixture, id)| Work {
                subtitle: fixture.subtitle,
                authors: id,
                series: fixture.series.map(|name| {
                    let found = series.iter().find(|series| series.name == name).unwrap();
                    (found, 1)
                }),
                title: fixture.title,
                ..work(fixture.work, None)
            })
            .collect();
        let rows: Vec<Popularity> = fixtures
            .iter()
            .map(|fixture| Popularity {
                id: fixture.work,
                score: fixture.score as f32,
                readers: fixture.score,
                ratings: fixture.score as u16,
                mean_rating: 4.0,
                editions: 1,
            })
            .collect();
        let meta = Meta { language: 0, pack: "core", month: "2000-01", base: "2000-01" };
        let segment =
            crate::reader::Segment::parse(segment(&meta, &works, &[], &authors));
        let ranked = ranks(0, "2000-01", &works, &rows, &authors, &[]);
        let ranks = crate::reader::Ranks::parse(ranked);
        crate::reader::Catalogue::new("en", vec![segment.unwrap()], ranks)
    }

    fn found(catalogue: &crate::reader::Catalogue, query: &str) -> Vec<u32> {
        let searcher = crate::search::Searcher::new(catalogue);
        searcher.search(query, 30).iter().map(|book| book.work).collect()
    }

    #[test]
    fn reader_reads_what_segment_writes() {
        let mut authors = Authors::default();
        authors.add(7, "Jane Austen");
        let series = Series { name: "Austen Novels".to_string(), members: vec![4, 12] };
        let works = [
            Work {
                title: "Emma",
                subtitle: "A Novel",
                alternate: "Emma Woodhouse",
                authors: &[7],
                year: 1815,
                cover: 99,
                tags: &[2, 5],
                themes: &[(3, 2), (0, 1)],
                series: Some((&series, 1)),
                description: "Matchmaking in Highbury.",
                translated: true,
                isbns: &[141_439_587],
                ..work(4, Some((1, 375_120_527)))
            },
            work(9, None),
            Work {
                authors: &[7],
                series: Some((&series, 2)),
                ..work(12, Some((2, 4242)))
            },
        ];
        let meta = Meta { language: 1, pack: "kids", month: "2000-02", base: "2000-01" };
        let bytes = segment(&meta, &works, &[3, 8], &authors);
        let read = crate::reader::Segment::parse(bytes).expect("segment");
        assert_eq!((read.pack.as_str(), read.language.as_str()), ("kids", "de"));
        assert!(!read.is_base());
        assert_eq!((read.work_count(), read.work(2), read.local_of(9)), (3, 12, Some(1)));
        assert_eq!(read.local_of(5), None);
        assert_eq!(read.tombstones, [3, 8]);
        let heads = read.heads(0);
        assert_eq!(
            (heads.title, heads.subtitle),
            ("Emma".to_string(), "A Novel".to_string())
        );
        assert_eq!(read.all_heads()[1].title, "Jetzt reicht's!");
        let facts = read.facts(0);
        assert_eq!((facts.year, facts.cover, facts.tags), (1815, 99, vec![2, 5]));
        assert_eq!((facts.themes, facts.position), (vec![3, 0], 1));
        assert!(read.facts(1).themes.is_empty());
        assert_eq!(read.tags.len(), tags::rules().len());
        assert_eq!(read.themes.len(), tags::themes().len());
        assert_eq!(read.themes[3].category, "theme");
        let author = read.author(facts.authors[0]);
        assert_eq!(
            (author.number, author.name.as_str(), author.works),
            (7, "Jane Austen", vec![0, 2])
        );
        let named = read.series(facts.series.expect("series"));
        assert_eq!((named.name.as_str(), named.members), ("Austen Novels", vec![4, 12]));
        let description = read.description(0).expect("description");
        assert_eq!(
            (description.text.as_str(), description.translated),
            ("Matchmaking in Highbury.", true)
        );
        assert_eq!(read.description(1), None);
        assert_eq!(
            (read.local_of_isbn(141_439_587), read.isbn_owners()),
            (Some(0), vec![(141_439_587, 0)])
        );
        let cover = read.library_cover(0).expect("cover");
        assert_eq!((cover.source, cover.key), (1, crate::reader::isbn_of(375_120_527)));
        assert_eq!(read.library_cover(2).expect("digar").key, "4242");
        assert_eq!(read.term("woodhouse").expect("term").title_works(), [0]);
        assert_eq!(read.term("austen").expect("term").author_slots(), [0]);
        let completed: Vec<String> =
            read.completions("wo", 5).into_iter().map(|term| term.text).collect();
        assert_eq!(completed, ["woodhouse"]);
        assert_eq!(read.tag_count(2), 1);
        let rows = [Popularity {
            id: 4,
            score: 12.5,
            readers: 30,
            ratings: 6,
            mean_rating: 4.25,
            editions: 9,
        }];
        let ranked = ranks(1, "2000-02", &works, &rows, &authors, &[(1_000_000_001, 4)]);
        let ranks = crate::reader::Ranks::parse(ranked).expect("ranks");
        let popularity = ranks.popularity(4).expect("popularity");
        assert_eq!(
            (popularity.score, popularity.readers, popularity.rating),
            (12.5, 30, 4.25)
        );
        assert_eq!((ranks.frequency("emma"), ranks.alias(1_000_000_001)), (1, Some(4)));
    }

    #[test]
    fn reader_resolves_chains_and_tombstones() {
        let pack = |month: &str, base: &str, works: &[Work], tombstones: &[u32]| {
            let meta = Meta { language: 0, pack: "core", month, base };
            let bytes = segment(&meta, works, tombstones, &Authors::default());
            crate::reader::Segment::parse(bytes).expect("segment")
        };
        let segments = vec![
            pack("2000-02", "2000-01", &[work(5, None)], &[4]),
            pack("1999-12", "1999-12", &[work(1, None)], &[]),
            pack("2000-01", "2000-01", &[work(4, None), work(6, None)], &[]),
        ];
        let current = crate::reader::current_segments(segments);
        let months: Vec<&str> =
            current.iter().map(|segment| segment.month.as_str()).collect();
        assert_eq!(months, ["2000-01", "2000-02"]);
        let catalogue = crate::reader::Catalogue::new("en", current, None);
        assert_eq!(catalogue.works(), [5, 6]);
        assert!(catalogue.book(4).is_none() && catalogue.book(1).is_none());
        let name = crate::reader::parse_name("en-young-adult-2026-11-05-2.bin");
        assert_eq!(name, Some(("en", "young-adult", "2026-11-05-2")));
        assert_eq!(crate::reader::parse_name("covers-en.bin"), None);
    }

    #[test]
    fn works_updates_take_off_phones_stay_on_the_website() {
        let pack = |pack, month, base, works: &[Work], tombstones: &[u32]| {
            let meta = Meta { language: 0, pack, month, base };
            let bytes = segment(&meta, works, tombstones, &Authors::default());
            crate::reader::Segment::parse(bytes).expect("segment")
        };
        let segments = vec![
            pack(crate::reader::WEB, "2000-02", "2000-02", &[work(4, None)], &[]),
            pack("core", "2000-01", "2000-01", &[work(4, None)], &[]),
            pack("core", "2000-02", "2000-01", &[work(5, None)], &[4]),
        ];
        let current = crate::reader::current_segments(segments);
        let catalogue = crate::reader::Catalogue::new("en", current, None);
        assert!(catalogue.book(4).is_some());
    }

    #[test]
    fn search_ranks_like_the_app() {
        let searcher = reader_catalogue(&[
            fixture(1, "Dune", "Frank Herbert", 2),
            fixture(2, "Dune Messiah", "Frank Herbert", 9),
            fixture(3, "Dunk Tank", "Bea Baker", 9),
            Fixture { subtitle: "A Guide", ..fixture(4, "Dune", "Sam Fan", 1) },
            fixture(5, "The Silmarillion", "John Tolkien", 5),
            fixture(6, "The Hobbit", "John Tolkien", 8),
            fixture(7, "Sand Castles", "Bea Baker", 4),
            fixture(8, "Slam Dunk", "Bea Baker", 0),
            fixture(9, "Silmarillion Notes", "Ann Author", 0),
            fixture(10, "Hobbit Lore", "Ann Author", 0),
        ]);
        let dune: Vec<u32> =
            found(&searcher, "dune").into_iter().filter(|&work| work < 4).collect();
        assert_eq!(dune, [1, 2, 3]);
        assert_eq!(found(&searcher, "silmarilion")[0], 5);
        assert_eq!(found(&searcher, "hobit")[0], 6);
        assert_eq!(found(&searcher, "dune fan")[0], 4);
        let herbert = crate::search::Searcher::new(&searcher).search("dune herbert", 1);
        assert_eq!(herbert[0].authors[0].name, "Frank Herbert");
        for query in ["", "  !!! ", "zzzzzz", "q"] {
            assert!(found(&searcher, query).is_empty(), "{query}");
        }
        let japanese = reader_catalogue(&[
            fixture(1, "ノルウェイの森", "村上春樹", 9),
            fixture(2, "海辺のカフカ", "村上春樹", 5),
            fixture(3, "森の生活", "ソロー", 2),
        ]);
        assert_eq!(found(&japanese, "ノルウェイ")[0], 1);
        assert_eq!(found(&japanese, "カフカ")[0], 2);
        let mut murakami = found(&japanese, "村上");
        murakami.sort_unstable();
        assert_eq!(murakami, [1, 2]);
    }

    #[test]
    fn search_puts_known_items_before_companions() {
        let trusted = reader_catalogue(&[
            fixture(1, "Novum Organum", "Francis Bacon", 9),
            fixture(2, "The Lightning Thief", "Rick Riordan", 5),
            Fixture {
                subtitle: "Study Guide",
                ..fixture(3, "Percy Jackson and the Lightning Thief", "Guide Press", 9)
            },
            fixture(4, "The Hobbit", "John Tolkien", 6),
            fixture(5, "The Hobbit and The Lord of the Rings", "John Tolkien", 9),
            fixture(6, "Gardens of the Moon", "Steven Erikson", 2),
            fixture(7, "Gardens of Montgomery", "Ann Montgomery", 9),
            fixture(8, "Harry Potter", "Jo Rowling", 5),
            Fixture {
                subtitle: "Complete Box Set",
                ..fixture(9, "Harry Potter", "Jo Rowling", 0)
            },
            fixture(10, "Unfinished Tales", "Christopher Tolkien", 0),
        ]);
        assert!(found(&trusted, "katja brandis seawalkers").is_empty());
        for (query, work) in [
            ("percy jackson the lightning thief", 2),
            ("lightning thief", 2),
            ("the hobbit", 4),
            ("hobit", 4),
            ("hobit tolkein", 4),
            ("gardens of the moon", 6),
        ] {
            let results = found(&trusted, query);
            assert_eq!(results.first(), Some(&work), "{query}");
            assert!(!results.contains(&3) && !results.contains(&5), "{query}");
        }
        assert_eq!(found(&trusted, "the hobbit and the lord of the rings")[0], 5);
        assert!(!found(&trusted, "harry potter").contains(&9));
        let volumes = reader_catalogue(&[
            Fixture {
                series: Some("Gregs Tagebuch"),
                ..fixture(1, "Von Idioten umzingelt!", "Jeff Kinney", 2)
            },
            fixture(2, "Gregs Tagebuch 2. Gibt's Probleme?", "Jeff Kinney", 2),
            Fixture {
                series: Some("Gregs Tagebuch"),
                ..fixture(3, "Jetzt reicht's!", "Jeff Kinney", 2)
            },
            fixture(4, "Tagebuch einer Reise", "Ann Author", 2),
        ]);
        let mut gregs = found(&volumes, "gregs tagebuch");
        gregs.sort_unstable();
        assert_eq!(gregs, [1, 2, 3]);
        for (title, companion) in [
            ("The Hobbit and The Lord of the Rings", true),
            ("The Hobbit / The Lord of the Rings", true),
            ("Die Firma / Die Akte", true),
            ("Der Zauberlehrling ; Die Doppelganger", true),
            ("The Lion, the Witch and the Wardrobe", false),
            ("The Old Man and the Sea", false),
            ("Pride & Prejudice", false),
            ("The City & The City", false),
            ("El poder / The Power", false),
            ("La Bella y La Bestia", false),
        ] {
            let book = crate::reader::Book {
                work: 1,
                title: title.to_string(),
                subtitle: String::new(),
                alternate: String::new(),
                authors: Vec::new(),
                year: 0,
                cover: 0,
                tags: Vec::new(),
                themes: Vec::new(),
                library_cover: None,
                language: String::new(),
            };
            assert_eq!(book.is_companion(), companion, "{title}");
        }
    }
}
