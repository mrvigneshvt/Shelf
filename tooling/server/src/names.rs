const FORMATS: [(u8, &str); 6] = [
    (1, "Hardcover"),
    (2, "Paperback"),
    (4, "Ebook"),
    (8, "Audiobook"),
    (16, "Comic"),
    (32, "Mass market"),
];

pub fn formats(bits: u8) -> impl Iterator<Item = &'static str> {
    FORMATS.iter().filter(move |(bit, _)| bits & bit != 0).map(|(_, name)| *name)
}

/// The name and the page of the record a library or Wikidata has under an identifier.
pub fn record_page(source: &str, id: &str) -> Option<(&'static str, String)> {
    let (name, address) = match source {
        "ol" if id.ends_with('A') => ("Open Library", "openlibrary.org/authors/"),
        "ol" => ("Open Library", "openlibrary.org/works/"),
        "wikidata" => ("Wikidata", "www.wikidata.org/wiki/"),
        "pg" => ("Project Gutenberg", "www.gutenberg.org/ebooks/"),
        "viaf" => ("VIAF", "viaf.org/viaf/"),
        "gnd" => ("GND", "d-nb.info/gnd/"),
        "isni" => ("ISNI", "isni.org/isni/"),
        "lc" => ("Library of Congress", "id.loc.gov/authorities/names/"),
        "bne" => ("BNE", "datos.bne.es/persona/"),
        _ => return None,
    };
    let is_safe = id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    is_safe.then(|| (name, format!("https://{address}{id}")))
}

/// The words of a name in alphabetical order, so that "King, Stephen" is "Stephen King".
fn key(name: &str) -> String {
    let lower = name.to_lowercase();
    let words = lower.split(|character: char| !character.is_alphanumeric());
    let mut words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    words.sort_unstable();
    words.join(" ")
}

/// Other names of an author, without repetitions and broken records.
pub fn aliases(name: &str, names: &[String], pseudonyms: &[&str]) -> Vec<String> {
    let mut seen = vec![key(name)];
    let names = names.iter().map(|name| (name.as_str(), ""));
    let pseudonyms = pseudonyms.iter().map(|name| (*name, " (pseudonym)"));
    let mut found = Vec::new();
    for (name, mark) in names.chain(pseudonyms) {
        let is_odd =
            |character: char| "/\\@".contains(character) || character.is_ascii_digit();
        let is_squeezed = name.contains(',') && !name.contains(", ");
        let key = key(name);
        if is_squeezed || name.contains(is_odd) || key.is_empty() || seen.contains(&key) {
            continue;
        }
        seen.push(key);
        found.push(format!("{name}{mark}"));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_are_listed_once() {
        let names = ["King, Stephen", "S. King", "King,S", "King 1947"].map(String::from);
        let found = aliases("Stephen King", &names, &["Richard Bachman", "S King"]);
        assert_eq!(found, ["S. King", "Richard Bachman (pseudonym)"]);
    }
}
