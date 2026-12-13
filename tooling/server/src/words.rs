use std::ops::RangeInclusive;
use unicode_normalization::UnicodeNormalization;

const MAX_WORD: usize = 24;
const TYPO_PREFIX: usize = 7;
const FULLWIDTH_OFFSET: u32 = 0xfee0;

pub const ARTICLES: [&str; 12] =
    ["the", "a", "an", "der", "die", "das", "le", "la", "les", "el", "los", "las"];

const FOLDED: [(&str, char); 20] = [
    ("áàâäãåąÁÀÂÄÃÅĄāĀăĂæÆ", 'a'),
    ("éèêëęěÉÈÊËĘĚēėĒĖ", 'e'),
    ("íìîïÍÌÎÏīįĪĮıİ", 'i'),
    ("óòôöõøÓÒÔÖÕØōŌőŐ", 'o'),
    ("úùûüůÚÙÛÜŮūųŪŲűŰ", 'u'),
    ("ñńňÑŃŇņŅ", 'n'),
    ("çćčÇĆČ", 'c'),
    ("ýÿÝ", 'y'),
    ("ßšśŠŚșȘşŞ", 's'),
    ("žźżŽŹŻ", 'z'),
    ("łľĺŁĽĹļĻ", 'l'),
    ("řŕŘŔŗŖ", 'r'),
    ("ďĎđĐ", 'd'),
    ("ťŤțȚţŢ", 't'),
    ("ģĢğĞ", 'g'),
    ("ķĶ", 'k'),
    ("أإآٱ", 'ا'),
    ("ى", 'ي'),
    ("ة", 'ه'),
    ("Ёё", 'е'),
];
const IGNORED: [RangeInclusive<char>; 7] = [
    '\''..='\'',
    '’'..='’',
    '\u{300}'..='\u{36f}',
    '\u{591}'..='\u{5c7}',
    '\u{640}'..='\u{640}',
    '\u{64b}'..='\u{65f}',
    '\u{670}'..='\u{670}',
];
const UNSPACED: [RangeInclusive<char>; 7] = [
    '\u{3040}'..='\u{30fa}',
    '\u{30fc}'..='\u{30ff}',
    '\u{31f0}'..='\u{31ff}',
    '\u{3400}'..='\u{4dbf}',
    '\u{4e00}'..='\u{9fff}',
    '\u{f900}'..='\u{faff}',
    '\u{ff66}'..='\u{ff9f}',
];
const UNCHANGED: [RangeInclusive<char>; 5] = [
    '\u{ac00}'..='\u{d7a3}',
    '\u{900}'..='\u{97f}',
    '\u{c00}'..='\u{c7f}',
    '\u{5d0}'..='\u{5ea}',
    '\u{620}'..='\u{6d3}',
];
const CYRILLIC: RangeInclusive<char> = '\u{400}'..='\u{4ff}';
const GREEK: [RangeInclusive<char>; 2] = ['\u{370}'..='\u{3ff}', '\u{1f00}'..='\u{1fff}'];

fn is_in(ranges: &[RangeInclusive<char>], character: char) -> bool {
    ranges.iter().any(|range| range.contains(&character))
}

fn fold(character: char) -> Option<char> {
    let narrow = match character {
        '\u{ff01}'..='\u{ff5e}' => {
            char::from_u32(character as u32 - FULLWIDTH_OFFSET)?.to_ascii_lowercase()
        }
        _ => character.to_ascii_lowercase(),
    };
    if narrow.is_ascii() {
        return narrow.is_ascii_alphanumeric().then_some(narrow);
    }
    let folded = FOLDED.iter().find(|(set, _)| set.contains(character));
    if let Some(&(_, folded)) = folded {
        return Some(folded);
    }
    if CYRILLIC.contains(&character) {
        return character.to_lowercase().next();
    }
    if is_in(&GREEK, character) {
        let letter = character.nfd().next()?.to_lowercase().next()?;
        return letter.is_alphabetic().then_some(if letter == 'ς' {
            'σ'
        } else {
            letter
        });
    }
    is_in(&UNCHANGED, character).then_some(character)
}

/// Splits text into words like the catalogue's index: without case and accents, and in
/// pairs of characters where a script has no spaces.
pub fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut run: Vec<char> = Vec::new();
    for character in text.chars().filter(|&character| !is_in(&IGNORED, character)) {
        if is_in(&UNSPACED, character) {
            finish_word(&mut word, &mut words);
            run.push(character);
            continue;
        }
        finish_run(&mut run, &mut words);
        match fold(character) {
            Some(folded) => word.push(folded),
            None => finish_word(&mut word, &mut words),
        }
        if word.chars().count() >= MAX_WORD {
            finish_word(&mut word, &mut words);
        }
    }
    finish_run(&mut run, &mut words);
    finish_word(&mut word, &mut words);
    words
}

fn finish_word(word: &mut String, words: &mut Vec<String>) {
    if !word.is_empty() {
        words.push(std::mem::take(word));
    }
}

fn finish_run(run: &mut Vec<char>, words: &mut Vec<String>) {
    match run.as_slice() {
        [] => {}
        [single] => words.push(single.to_string()),
        pairs => words.extend(pairs.windows(2).map(|pair| pair.iter().collect())),
    }
    run.clear();
}

pub fn allowed_typos(word: &str) -> usize {
    match word.chars().count() {
        0..=3 => 0,
        4..=6 => 1,
        _ => 2,
    }
}

/// Hashes of the first characters of `word` without up to `removed` of them, as the
/// catalogue's index stores them.
pub fn typo_hashes(word: &str, removed: usize) -> Vec<u32> {
    let mut found: Vec<Vec<char>> = vec![word.chars().take(TYPO_PREFIX).collect()];
    let mut start = 0;
    for _ in 0..removed {
        let end = found.len();
        for text in start..end {
            for skipped in 0..found[text].len() {
                let mut shorter = found[text].clone();
                shorter.remove(skipped);
                found.push(shorter);
            }
        }
        start = end;
    }
    let hashes = found.iter().map(|text| hash(&text.iter().collect::<String>()));
    let mut hashes: Vec<u32> = hashes.collect();
    hashes.sort_unstable();
    hashes.dedup();
    hashes
}

pub fn hash(text: &str) -> u32 {
    let mix = |hash: u32, byte: u8| (hash ^ u32::from(byte)).wrapping_mul(16_777_619);
    text.bytes().fold(2_166_136_261, mix)
}

/// Edits, including swapped neighbours, that turn one word into the other.
pub fn distance(left: &str, right: &str) -> usize {
    let mut letters = [['\0'; MAX_WORD]; 2];
    let [left, right] = [(0, left), (1, right)].map(|(index, word)| {
        let count = word.chars().take(MAX_WORD).count();
        letters[index].iter_mut().zip(word.chars()).for_each(|(to, from)| *to = from);
        count
    });
    let mut rows = [[0; MAX_WORD + 1]; MAX_WORD + 1];
    rows[0] = std::array::from_fn(|index| index);
    for i in 1..=left {
        rows[i][0] = i;
        for j in 1..=right {
            let [a, b] = [letters[0][i - 1], letters[1][j - 1]];
            let replaced = rows[i - 1][j - 1] + usize::from(a != b);
            let edited = replaced.min(rows[i - 1][j] + 1).min(rows[i][j - 1] + 1);
            let is_swapped =
                i > 1 && j > 1 && a == letters[1][j - 2] && letters[0][i - 2] == b;
            rows[i][j] = match is_swapped {
                true => edited.min(rows[i - 2][j - 2] + 1),
                false => edited,
            };
        }
    }
    rows[left][right]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_lose_case_accents_and_punctuation() {
        assert_eq!(words("Les Misérables: Ça!"), ["les", "miserables", "ca"]);
        assert_eq!(words("O'Brien’s ＡＢ１"), ["obriens", "ab1"]);
        assert_eq!(words("Ёлка Όμηρος"), ["елка", "ομηροσ"]);
        assert_eq!(words("ノルウェイ 村"), ["ノル", "ルウ", "ウェ", "ェイ", "村"]);
        assert_eq!(words(&"a".repeat(30)), ["a".repeat(24), "a".repeat(6)]);
    }

    #[test]
    fn distances_count_edits_and_swaps() {
        assert_eq!(distance("poter", "potter"), 1);
        assert_eq!(distance("teh", "the"), 1);
        assert_eq!(distance("kitten", "sitting"), 3);
    }
}
