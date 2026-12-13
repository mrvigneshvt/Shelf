use crate::shelf::Shelf;
use std::{collections::HashSet, fmt::Write, fs, io, path::Path};

const BOOKS_PER_FILE: usize = 15_000;
/// The least known books beyond these have little on their pages.
const BOOKS_PER_LANGUAGE: usize = 900_000;
const SITE: &str = "https://shlf.bid";
const PAGES: [&str; 4] = ["/", "/api", "/docs", "/lost-books"];

/// Writes `sitemap.xml` and `sitemap/` for a catalogue: the best known books of
/// every language, most read first, each with its author, its series and its cover.
pub fn write_sitemap(catalogue: &Path, data: &Path) -> io::Result<()> {
    let shelf = Shelf::open(catalogue, data)?;
    let directory = data.join("sitemap.new");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory)?;

    let mut files = vec!["pages.xml".to_string()];
    let pages = PAGES.iter().map(|page| entry("url", page, None));
    fs::write(directory.join("pages.xml"), document("urlset", pages))?;
    for language in 0..shelf.books.languages.len() as u8 {
        let numbers = 0..shelf.books.editions().len() as u32;
        let is_own = |number: &u32| shelf.books.edition(*number).language == language;
        let editions: Vec<u32> =
            numbers.filter(is_own).take(BOOKS_PER_LANGUAGE).collect();
        let code = shelf.books.code(language);
        for (index, editions) in editions.chunks(BOOKS_PER_FILE).enumerate() {
            let name = format!("{code}-{index}.xml");
            let list = (index == 0).then(|| entry("url", &format!("/l/{code}"), None));
            let entries = list.into_iter().chain(entries(&shelf, editions));
            fs::write(directory.join(&name), document("urlset", entries))?;
            files.push(name);
        }
    }

    let index =
        files.iter().map(|name| entry("sitemap", &format!("/sitemap/{name}"), None));
    fs::write(data.join("sitemap.xml.new"), document("sitemapindex", index))?;
    let _ = fs::remove_dir_all(data.join("sitemap"));
    fs::rename(&directory, data.join("sitemap"))?;
    fs::rename(data.join("sitemap.xml.new"), data.join("sitemap.xml"))
}

fn entries(shelf: &Shelf, editions: &[u32]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for &number in editions {
        let (edition, card) = shelf.card(number);
        let code = shelf.books.code(edition.language);
        let book = (shelf.link(edition), shelf.cover(edition, 320));
        let author = shelf.authors(&card).first().map(|(author, _)| {
            let number = shelf.author_number(*author);
            (format!("/a/{number}/{code}"), shelf.photo(number, 192))
        });
        let series = edition.series();
        let series =
            series.map(|series| (shelf.series_link(series, edition.language), None));
        for (link, image) in [Some(book), author, series].into_iter().flatten() {
            if !link.is_empty() && seen.insert(link.clone()) {
                entries.push(entry("url", &link, image));
            }
        }
    }
    entries
}

fn entry(tag: &str, link: &str, image: Option<String>) -> String {
    let image = image.map(|image| {
        format!("<image:image><image:loc>{SITE}{image}</image:loc></image:image>")
    });
    format!("<{tag}><loc>{SITE}{link}</loc>{}</{tag}>", image.unwrap_or_default())
}

fn document(tag: &str, entries: impl IntoIterator<Item = String>) -> String {
    let mut document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <{tag} xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\" \
         xmlns:image=\"http://www.google.com/schemas/sitemap-image/1.1\">"
    );
    document.extend(entries);
    let _ = write!(document, "</{tag}>");
    document
}
