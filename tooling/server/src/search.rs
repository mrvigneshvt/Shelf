use crate::{
    books::{Books, CardWords, Edition},
    words::{ARTICLES, allowed_typos, distance, typo_hashes, words},
};
use rustc_hash::FxHashMap;
use std::ops::Range;

const CANDIDATES: usize = 256;
const FEW_MATCHES: usize = 24;
/// How much a search may look up, with reading the words of a book as several lookups.
const LOOKUPS: usize = 10_000;
const CARD_LOOKUPS: usize = 6;
const MAX_WORDS: usize = 16;
const LONG_QUERY: usize = 5;
const MAX_OMITTED: usize = 10;
const MAX_SORTED: usize = 8_000;
const MAX_TYPOS: usize = 12;
const COMMON_WORD: usize = 500;

const EXACT: f64 = 1.0;
const LONG_COMPLETION: f64 = 0.9;
const SHORT_COMPLETION: f64 = 0.75;
const ONE_TYPO: f64 = 0.72;
const TWO_TYPOS: f64 = 0.5;
const ANCHOR: f64 = 0.8;
const AUTHOR_FIELD: f64 = 0.85;

const SAME_TITLE: f64 = 1.0;
const TITLE_START: f64 = 0.5;
const IN_TITLE: f64 = 0.4;
const OTHER_TITLE: f64 = 0.6;
const EXTRA_WORD: f64 = 0.04;
const COVERAGE: f64 = 0.4;
const TITLE_AND_AUTHOR: f64 = 0.5;
const ONLY_AUTHOR: f64 = 1.0;
const SERIES_START: f64 = 0.9;
const POPULARITY: f64 = 0.95;
const COMPANION: f64 = 0.7;
const RELEVANT: f64 = 0.45;

const COMPANIONS: [&str; 24] = [
    "analysis",
    "annual",
    "box",
    "boxed",
    "bundle",
    "calendar",
    "coffret",
    "collection",
    "coloring",
    "companion",
    "gesamtausgabe",
    "guide",
    "integrale",
    "journal",
    "notes",
    "omnibus",
    "planner",
    "quiz",
    "sammelband",
    "set",
    "summary",
    "trilogie",
    "trilogy",
    "workbook",
];

pub struct Hit {
    pub edition: u32,
    pub score: f64,
}

/// One word of the query and what it may stand for in the index.
struct Word {
    text: String,
    exact: Option<u32>,
    completions: Range<u32>,
    completion: f64,
    typos: Vec<(u32, f64)>,
    rarity: f64,
    uses: usize,
}

struct Match {
    term: Option<u32>,
    value: f64,
    is_completed: bool,
}

pub struct Query<'a> {
    books: &'a Books,
    words: Vec<Word>,
    articles: Vec<u32>,
    wants_companion: bool,
}

/// A position in a sorted list that only moves forward.
struct Steps<'a>(&'a [u32]);

impl Steps<'_> {
    fn reach(&mut self, edition: u32) -> bool {
        let mut step = 1;
        while step < self.0.len() && self.0[step] < edition {
            step *= 2;
        }
        let near = &self.0[..self.0.len().min(step + 1)];
        self.0 = &self.0[near.partition_point(|&known| known < edition)..];
        self.0.first() == Some(&edition)
    }
}

/// The editions with a word: sorted lists of those with each of its spellings.
struct Lists<'a>(Vec<Steps<'a>>);

impl Lists<'_> {
    /// The first edition of any list from this one on.
    fn from(&mut self, edition: u32) -> Option<u32> {
        let heads = self.0.iter_mut().filter_map(|list| {
            list.reach(edition);
            list.0.first().copied()
        });
        heads.min()
    }
}

impl<'a> Query<'a> {
    pub fn new(books: &'a Books, text: &str) -> Query<'a> {
        let mut texts = words(text);
        texts.truncate(MAX_WORDS);
        let last = texts.len().saturating_sub(1);
        let found = texts.iter().enumerate();
        let found = found.map(|(index, text)| Word::new(books, text, index == last));
        let articles = ARTICLES.iter().filter_map(|article| books.terms.find(article));
        let wants_companion =
            texts.iter().any(|text| COMPANIONS.contains(&text.as_str()));
        Query {
            books,
            words: found.collect(),
            articles: articles.collect(),
            wants_companion,
        }
    }

    /// The best `limit` books that `accepts` allows, best first, one edition per book.
    /// Tolerates a missing word, typos and then any match only if the words as typed find
    /// too little.
    pub fn search(
        mut self,
        limit: usize,
        accepts: impl Fn(u32, &Edition) -> bool,
    ) -> Vec<Hit> {
        if self.words.is_empty() {
            return Vec::new();
        }
        let wanted = CANDIDATES.max(2 * limit);
        let enough = if self.words.len() >= LONG_QUERY { 1 } else { FEW_MATCHES };
        let mut found = self.with_all(&self.all_words(), wanted, LOOKUPS, &accepts);
        if found.len() < enough {
            found.extend(self.without_one(&accepts));
            self.words.iter_mut().for_each(|word| word.add_typos(self.books));
            found.extend(self.with_all(&self.all_words(), wanted, LOOKUPS, &accepts));
        }
        if found.len() < enough {
            let share = wanted / self.words.len();
            let single =
                self.words.iter().flat_map(|word| self.with_word(word, share, &accepts));
            found.extend(single);
        }
        found.sort_unstable();
        found.dedup();
        self.ranked(&found, limit)
    }

    fn all_words(&self) -> Vec<&Word> {
        self.words.iter().collect()
    }

    /// Editions with all words but any one of them.
    fn without_one(&self, accepts: &impl Fn(u32, &Edition) -> bool) -> Vec<u32> {
        if !(3..=MAX_OMITTED).contains(&self.words.len()) {
            return Vec::new();
        }
        let found = (0..self.words.len()).flat_map(|omitted| {
            let mut others = self.all_words();
            others.remove(omitted);
            self.with_all(&others, FEW_MATCHES, LOOKUPS / self.words.len(), accepts)
        });
        found.collect()
    }

    /// The most popular editions with a word: some with the word itself, some with one it
    /// starts and some with each similar one.
    fn with_word(
        &self,
        word: &Word,
        wanted: usize,
        accepts: &impl Fn(u32, &Edition) -> bool,
    ) -> Vec<u32> {
        let completed = word.completed(self.books, true);
        let mut lists = word.lists(self.books).0;
        lists.insert(0, Steps(&completed));
        let wanted = |index: usize| if index < 2 { wanted } else { wanted / MAX_TYPOS };
        let is_accepted = |number: &&u32| accepts(**number, self.books.edition(**number));
        let found = lists.iter().enumerate().flat_map(|(index, list)| {
            let checked = list.0.iter().take(LOOKUPS);
            checked.filter(is_accepted).take(wanted(index)).copied()
        });
        let mut found: Vec<u32> = found.collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// The most popular editions with all words. All lists are sorted by popularity, so an
    /// edition missing in one lets the others skip to the next one there.
    fn with_all(
        &self,
        words: &[&Word],
        wanted: usize,
        mut lookups: usize,
        accepts: &impl Fn(u32, &Edition) -> bool,
    ) -> Vec<u32> {
        if let [word] = words {
            return self.with_word(word, wanted, accepts);
        }
        let mut words = words.to_vec();
        words.sort_by_key(|word| word.uses);
        let completed = words[0].completed(self.books, false);
        let mut lists: Vec<Lists> =
            words.iter().map(|word| word.lists(self.books)).collect();
        lists[0].0.push(Steps(&completed));
        let per_edition = lists.iter().map(|lists| lists.0.len().max(1)).sum();

        let mut found = Vec::new();
        let mut card = CardWords::default();
        let mut next = 0;
        while found.len() < wanted && lookups > 0 {
            lookups = lookups.saturating_sub(per_edition);
            let Some(number) = lists[0].from(next) else { break };
            let mut completions = None;
            next = number;
            for (word, lists) in words.iter().zip(&mut lists).skip(1) {
                let listed = lists.from(number);
                if listed != Some(number) && !word.completions.is_empty() {
                    completions = Some(&word.completions);
                } else {
                    next = next.max(listed.unwrap_or(u32::MAX));
                }
            }
            if next > number {
                continue;
            }
            next = number + 1;
            let edition = self.books.edition(number);
            if let Some(completions) = completions {
                lookups = lookups.saturating_sub(CARD_LOOKUPS);
                self.books.read_words(edition, &mut card);
                if !card.all().any(|term| completions.contains(term)) {
                    continue;
                }
            }
            if accepts(number, edition) {
                found.push(number);
            }
        }
        found
    }

    fn matched(&self, card: &CardWords) -> Vec<Match> {
        let matched = self.words.iter().map(|word| {
            let mut best = Match { term: word.exact, value: 0.0, is_completed: false };
            let titles = card.title.iter().chain(&card.alternate).chain(&card.series);
            let titles = titles.map(|&term| (term, 1.0));
            let authors = card.authors.iter().map(|&term| (term, AUTHOR_FIELD));
            for (term, field) in titles.chain(authors) {
                let value = word.value(term) * field;
                if value > best.value {
                    let is_completed =
                        Some(term) != word.exact && word.completions.contains(&term);
                    best = Match { term: Some(term), value, is_completed };
                }
            }
            best
        });
        matched.collect()
    }

    fn score(
        &self,
        edition: &Edition,
        card: &CardWords,
        matches: &[Match],
    ) -> Option<f64> {
        let count = matches.len() as f64;
        let matched = matches.iter().filter(|found| found.value > 0.0).count();
        let is_anchored = matches.iter().any(|found| found.value >= ANCHOR);
        if matched == 0 || !is_anchored && matched < matches.len() {
            return None;
        }
        let share = matched as f64 / count;
        let rarity: f64 = self.words.iter().map(|word| word.rarity).sum();
        let text = matches.iter().zip(&self.words);
        let text: f64 = text.map(|(found, word)| found.value * word.rarity).sum();
        let mut score = text / rarity * share * share;
        score += POPULARITY * f64::from(edition.popularity) * share;
        score += self.title_score(card, matches);
        if edition.is_companion() {
            score -= COMPANION;
        }
        if self.is_first_of_series(edition, card) {
            score += SERIES_START;
        }
        Some(score)
    }

    fn title_score(&self, card: &CardWords, matches: &[Match]) -> f64 {
        let count = matches.len();
        let confidence =
            matches.iter().map(|found| found.value).sum::<f64>() / count as f64;
        let query: Vec<u32> =
            matches.iter().map(|found| found.term.unwrap_or(u32::MAX)).collect();
        let is_completed = matches.last().is_some_and(|found| found.is_completed);
        let value = |title: &[u32], main: usize| {
            self.same_title(title, main, &card.subtitle, &query, is_completed)
        };
        let mut best = value(&card.title, card.main_title);
        if !card.alternate.is_empty() {
            best = best.max(OTHER_TITLE * value(&card.alternate, card.main_alternate));
        }
        if !card.series.is_empty() {
            let labelled = [card.series.as_slice(), &card.title].concat();
            let main = card.series.len() + card.main_title;
            best = best.max(OTHER_TITLE * value(&labelled, main));
        }

        let titles = [&card.title, &card.subtitle, &card.alternate, &card.series];
        let in_titles = |term: &&u32| titles.iter().any(|title| title.contains(term));
        let titled = query.iter().filter(in_titles).count();
        let credited = query.iter().filter(|term| card.authors.contains(term)).count();
        let covered = ((titled + credited) as f64 / count as f64).min(1.0);
        let mut score = best.max(0.0) * confidence + COVERAGE * covered;
        if titled.max(credited) < count && count <= titled + credited {
            score += TITLE_AND_AUTHOR;
        }
        if credited == count && titled < count {
            score += ONLY_AUTHOR * confidence;
        }
        score
    }

    fn same_title(
        &self,
        title: &[u32],
        main: usize,
        subtitle: &[u32],
        query: &[u32],
        is_completed: bool,
    ) -> f64 {
        let main = &title[..main.min(title.len())];
        let wanted = self.without_article(query);
        let is_same =
            [title, main].iter().any(|title| self.without_article(title) == wanted);
        let is_contained = || {
            let whole = [title, subtitle].concat();
            whole.windows(query.len()).any(|part| part == query)
        };
        let value = match is_same && !is_completed {
            true => SAME_TITLE,
            false if title.starts_with(query) => TITLE_START,
            false if is_contained() => IN_TITLE,
            false => 0.0,
        };
        value - (EXTRA_WORD * main.len().saturating_sub(query.len()) as f64).min(0.3)
    }

    fn without_article<'b>(&self, title: &'b [u32]) -> &'b [u32] {
        match title {
            [first, rest @ ..] if !rest.is_empty() && self.articles.contains(first) => {
                rest
            }
            _ => title,
        }
    }

    fn is_first_of_series(&self, edition: &Edition, card: &CardWords) -> bool {
        let Some(series) = edition.series() else { return false };
        let query = self.words.iter().map(|word| word.exact);
        query.eq(card.series.iter().map(|&term| Some(term)))
            && self
                .books
                .volumes(series)
                .first()
                .is_some_and(|[_, group]| *group == edition.group)
    }

    /// Whether all words of a title, articles aside, are in the query.
    fn names(&self, title: &[u32], matches: &[Match]) -> bool {
        let mut words =
            title.iter().filter(|term| !self.articles.contains(term)).peekable();
        words.peek().is_some()
            && words.all(|term| matches.iter().any(|found| found.term == Some(*term)))
    }

    fn ranked(&self, candidates: &[u32], limit: usize) -> Vec<Hit> {
        let mut card = CardWords::default();
        let mut is_known_item = false;
        let mut hits: Vec<(Hit, bool)> = Vec::with_capacity(candidates.len());
        for &number in candidates {
            let edition = self.books.edition(number);
            self.books.read_words(edition, &mut card);
            let matches = self.matched(&card);
            let Some(score) = self.score(edition, &card, &matches) else { continue };
            let is_hidden = edition.is_companion() && {
                let whole = [card.title.as_slice(), &card.subtitle].concat();
                !self.names(&whole, &matches)
            };
            is_known_item |= !edition.is_companion()
                && self.names(
                    &card.title[..card.main_title.min(card.title.len())],
                    &matches,
                );
            hits.push((Hit { edition: number, score }, is_hidden));
        }
        if is_known_item && !self.wants_companion {
            hits.retain(|(_, is_hidden)| !is_hidden);
        }

        let mut best: FxHashMap<u32, Hit> = FxHashMap::default();
        for (hit, _) in hits {
            let group = self.books.edition(hit.edition).group;
            let known = best.entry(group).or_insert(Hit { ..hit });
            let language = |hit: &Hit| self.books.edition(hit.edition).language;
            let score = known.score.max(hit.score);
            if language(&hit) < language(known) {
                known.edition = hit.edition;
            }
            known.score = score;
        }
        let mut hits: Vec<Hit> = best.into_values().collect();
        hits.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.edition.cmp(&b.edition)));
        let relevant = hits.first().map_or(0.0, |hit| hit.score * RELEVANT);
        hits.retain(|hit| hit.score >= relevant);
        hits.truncate(limit);
        hits
    }
}

impl Word {
    fn new(books: &Books, text: &str, is_last: bool) -> Word {
        let terms = &books.terms;
        let exact = terms.find(text);
        let exact_uses = exact.map_or(0, |term| terms.postings(term).len());
        let completions = if is_last { terms.starting_with(text) } else { 0..0 };
        let uses = exact_uses.max(terms.postings_of(&completions).len());
        let is_long = text.chars().count() >= 4;
        Word {
            text: text.to_string(),
            exact,
            completions,
            completion: if is_long { LONG_COMPLETION } else { SHORT_COMPLETION },
            typos: Vec::new(),
            rarity: rarity(books, uses),
            uses,
        }
    }

    fn add_typos(&mut self, books: &Books) {
        if self.uses >= COMMON_WORD {
            return;
        }
        self.typos = similar(books, &self.text);
        let uses = self.typos.iter().map(|&(term, _)| books.terms.postings(term).len());
        self.uses += uses.sum::<usize>();
        self.rarity = rarity(books, self.uses);
    }

    fn value(&self, term: u32) -> f64 {
        if Some(term) == self.exact {
            return EXACT;
        }
        if self.completions.contains(&term) {
            return self.completion;
        }
        let typo = self.typos.iter().find(|(known, _)| *known == term);
        typo.map_or(0.0, |&(_, value)| value)
    }

    /// The lists of the word itself and its misspellings; completions are too many.
    fn lists<'a>(&self, books: &'a Books) -> Lists<'a> {
        let typos = self.typos.iter().map(|&(term, _)| term);
        let terms = self.exact.into_iter().chain(typos);
        Lists(terms.map(|term| Steps(books.terms.postings(term))).collect())
    }

    /// Editions with a word that starts like this one, most popular first.
    fn completed(&self, books: &Books, only_best: bool) -> Vec<u32> {
        let terms = &books.terms;
        let all = terms.postings_of(&self.completions);
        let is_long = only_best || all.len() > MAX_SORTED;
        if let Some(best) = terms.common_prefix(&self.completions).filter(|_| is_long) {
            return best.to_vec();
        }
        let share = MAX_SORTED / self.completions.len().max(1);
        let lists = self.completions.clone().map(|term| terms.postings(term));
        let mut found: Vec<u32> =
            lists.flat_map(|list| list.iter().take(share)).copied().collect();
        found.sort_unstable();
        found.dedup();
        found
    }
}

fn rarity(books: &Books, uses: usize) -> f64 {
    let total = books.editions.len() as f64;
    ((total + 1.0) / (uses as f64 + 1.0)).max(1.0).ln() + 1.0
}

/// Words of the catalogue that differ from `text` by a typo or two.
fn similar(books: &Books, text: &str) -> Vec<(u32, f64)> {
    let allowed = allowed_typos(text);
    if allowed == 0 || text.contains(|character: char| character.is_numeric()) {
        return Vec::new();
    }
    let hashes = typo_hashes(text, allowed).into_iter();
    let mut terms: Vec<u32> = hashes.flat_map(|hash| books.terms.typos(hash)).collect();
    terms.sort_unstable();
    terms.dedup();
    let length = text.chars().count();
    let near = terms.into_iter().filter_map(|term| {
        let known = books.terms.text(term);
        if known.chars().count().abs_diff(length) > allowed {
            return None;
        }
        let distance = distance(text, known);
        (1..=allowed).contains(&distance).then_some((term, distance))
    });
    let mut near: Vec<(u32, usize)> = near.collect();
    let uses = |term: u32| books.terms.postings(term).len();
    near.sort_by_key(|&(term, distance)| (distance, std::cmp::Reverse(uses(term))));
    near.truncate(MAX_TYPOS);
    let value = |distance| if distance == 1 { ONE_TYPO } else { TWO_TYPOS };
    near.into_iter().map(|(term, distance)| (term, value(distance))).collect()
}

impl CardWords {
    fn all(&self) -> impl Iterator<Item = &u32> {
        let titles = self.title.iter().chain(&self.alternate).chain(&self.series);
        titles.chain(&self.authors)
    }
}
