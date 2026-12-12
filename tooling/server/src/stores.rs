use crate::lab::Price;
use crate::library::{Library, Member};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

const FRESH_SECONDS: u64 = 30 * 86_400;

const STORES: &[(&str, &str, &str, &str)] = &[
    (
        "en",
        "Bookshop.org",
        "https://bookshop.org/search?keywords={}",
        "https://bookshop.org/book/{}",
    ),
    ("en", "Barnes & Noble", "https://www.barnesandnoble.com/s/{}", ""),
    ("en", "Waterstones", "https://www.waterstones.com/books/search/term/{}", ""),
    (
        "en",
        "Blackwell's",
        "https://blackwells.co.uk/bookshop/search/?keyword={}",
        "https://blackwells.co.uk/bookshop/product/{}",
    ),
    ("en", "Powell's", "https://www.powells.com/searchresults?keyword={}", ""),
    (
        "en",
        "Booktopia",
        "https://www.booktopia.com.au/search?keywords={}",
        "https://www.booktopia.com.au/book/{}.html",
    ),
    ("en", "Amazon", "https://www.amazon.com/s?k={}", ""),
    ("de", "Thalia", "https://www.thalia.de/suche?sq={}", ""),
    ("de", "Hugendubel", "https://www.hugendubel.de/de/search?q={}", ""),
    ("de", "Osiander", "https://www.osiander.de/suche?sq={}", ""),
    ("de", "Thalia.at", "https://www.thalia.at/suche?sq={}", ""),
    ("de", "Orell Füssli", "https://www.orellfuessli.ch/suche?sq={}", ""),
    ("de", "Ex Libris", "https://www.exlibris.ch/de/suche/?q={}", ""),
    ("de", "Amazon.de", "https://www.amazon.de/s?k={}", ""),
    ("fr", "Fnac", "https://www.fnac.com/SearchResult/ResultList.aspx?Search={}", ""),
    (
        "fr",
        "Decitre",
        "https://www.decitre.fr/search?search={}",
        "https://www.decitre.fr/livres/{}.html",
    ),
    (
        "fr",
        "Place des Libraires",
        "https://www.placedeslibraires.fr/listeliv.php?base=allbooks&mots_recherche={}",
        "",
    ),
    (
        "fr",
        "Les Libraires",
        "https://www.leslibraires.fr/recherche/?q={}",
        "https://www.leslibraires.fr/livre/{}",
    ),
    ("fr", "Cultura", "https://www.cultura.com/search/results?search_query={}", ""),
    ("fr", "Renaud-Bray", "https://www.renaud-bray.com/Recherche.aspx?words={}", ""),
    ("fr", "Amazon.fr", "https://www.amazon.fr/s?k={}", ""),
    ("es ca", "Casa del Libro", "https://www.casadellibro.com/?query={}", ""),
    (
        "es ca",
        "Todos tus libros",
        "https://www.todostuslibros.com/busquedas?keyword={}",
        "https://www.todostuslibros.com/libros/x_{}",
    ),
    ("es", "Fnac.es", "https://www.fnac.es/SearchResult/ResultList.aspx?Search={}", ""),
    ("es ca", "La Central", "https://www.lacentral.com/buscador?s={}", ""),
    ("ca", "Abacus", "https://www.abacus.coop/ca/search?q={}", ""),
    ("es", "Buscalibre", "https://www.buscalibre.com.mx/libros/search?q={}", ""),
    ("es ca", "Amazon.es", "https://www.amazon.es/s?k={}", ""),
    ("it", "IBS", "https://www.ibs.it/search/?ts=as&query={}", ""),
    ("it", "laFeltrinelli", "https://www.lafeltrinelli.it/search/?ts=as&query={}", ""),
    ("it", "Mondadori Store", "https://www.mondadoristore.it/search?g={}", ""),
    (
        "it",
        "Libraccio",
        "https://www.libraccio.it/src/?xy={}",
        "https://www.libraccio.it/libro/{}/",
    ),
    (
        "it",
        "Hoepli",
        "https://www.hoepli.it/cerca/libri.aspx?query={}",
        "https://www.hoepli.it/libro/x/{}.html",
    ),
    ("it", "Amazon.it", "https://www.amazon.it/s?k={}", ""),
    ("nl", "Bol.com", "https://www.bol.com/nl/nl/s/?searchtext={}", ""),
    ("nl", "Libris", "https://www.libris.nl/zoeken?query={}", ""),
    ("nl", "Athenaeum", "https://athenaeumscheltema.nl/zoek?q={}", ""),
    ("nl", "Amazon.nl", "https://www.amazon.nl/s?k={}", ""),
    ("pt", "Bertrand", "https://www.bertrand.pt/pesquisa/{}", ""),
    ("pt", "Wook", "https://www.wook.pt/pesquisa?keyword={}", ""),
    ("pt", "Fnac.pt", "https://www.fnac.pt/SearchResult/ResultList.aspx?Search={}", ""),
    ("pt", "Travessa", "https://www.travessa.com.br/Busca.aspx?d=1&bt={}", ""),
    ("pt", "Amazon.com.br", "https://www.amazon.com.br/s?k={}", ""),
    ("pl", "Empik", "https://www.empik.com/szukaj/produkt?q={}", ""),
    ("pl", "TaniaKsiazka", "https://www.taniaksiazka.pl/Szukaj/q-{}", ""),
    ("pl", "Czytam", "https://czytam.pl/szukaj?q={}", ""),
    ("pl", "Matras", "https://www.matras.pl/szukaj?q={}", ""),
    ("pl", "Amazon.pl", "https://www.amazon.pl/s?k={}", ""),
    ("sv", "Adlibris", "https://www.adlibris.com/se/sok?q={}", ""),
    ("sv", "Akademibokhandeln", "https://www.akademibokhandeln.se/sok?sokfraga={}", ""),
    (
        "sv",
        "Bokus",
        "https://www.bokus.com/cgi-bin/product_search.cgi?search_word={}",
        "https://www.bokus.com/bok/{}",
    ),
    ("sv", "Amazon.se", "https://www.amazon.se/s?k={}", ""),
    ("da", "Saxo", "https://www.saxo.com/dk/soeg?query={}", ""),
    ("da", "Bog & idé", "https://www.bog-ide.dk/search?q={}", ""),
    ("no", "Ark", "https://www.ark.no/search?text={}", ""),
    ("no", "Norli", "https://www.norli.no/search?q={}", ""),
    ("no", "Adlibris", "https://www.adlibris.com/no/sok?q={}", ""),
    ("fi", "Adlibris", "https://www.adlibris.com/fi/haku?q={}", ""),
    ("fi", "Suomalainen Kirjakauppa", "https://www.suomalainen.com/search?q={}", ""),
    ("fi", "Prisma", "https://www.prisma.fi/haku?search={}", ""),
    ("et", "Rahva Raamat", "https://www.rahvaraamat.ee/otsing?q={}", ""),
    ("et", "Apollo", "https://www.apollo.ee/catalogsearch/result/?q={}", ""),
    ("lv", "Jāņa Rozes", "https://www.janisroze.lv/lv/catalogsearch/result/?q={}", ""),
    ("lv lt", "Mnogoknig", "https://mnogoknig.com/en/search?q={}", ""),
    ("lt", "Knygos.lt", "https://www.knygos.lt/lt/paieska?q={}", ""),
    ("cs", "Knihy Dobrovský", "https://www.knihydobrovsky.cz/vyhledavani?search={}", ""),
    ("cs", "Martinus", "https://www.martinus.cz/search?q={}", ""),
    ("hu", "Bookline", "https://bookline.hu/search/search.action?searchfield={}", ""),
    ("ro", "Libris", "https://www.libris.ro/search?iv.q={}", ""),
    ("ro", "Elefant", "https://www.elefant.ro/search?SearchTerm={}", ""),
    ("ro", "Cărturești", "https://carturesti.ro/product/search/{}", ""),
    ("hr", "Hoću knjigu", "https://hocuknjigu.hr/?s={}", ""),
    ("hr", "Knjiga.hr", "https://knjiga.hr/?s={}", ""),
    ("sr", "Vulkan", "https://www.knjizare-vulkan.rs/proizvodi?search={}", ""),
    ("sr", "Knjižara.com", "https://www.knjizara.com/pretraga?q={}", ""),
    ("bg", "Helikon", "https://www.helikon.bg/search?q={}", ""),
    ("bg", "Ciela", "https://www.ciela.com/catalogsearch/result/?q={}", ""),
    ("el", "Public", "https://www.public.gr/search?text={}", ""),
    ("tr", "D&R", "https://www.dr.com.tr/search?q={}", ""),
    ("tr", "BKM Kitap", "https://www.bkmkitap.com/arama?q={}", ""),
    ("tr", "idefix", "https://www.idefix.com/arama?q={}", ""),
    ("tr", "Amazon.com.tr", "https://www.amazon.com.tr/s?k={}", ""),
    ("uk", "Yakaboo", "https://www.yakaboo.ua/ua/search?q={}", ""),
    ("uk", "Nash Format", "https://nashformat.ua/search?keyword={}", ""),
    ("ru", "Labirint", "https://www.labirint.ru/search/{}/", ""),
    ("ru", "Bookvoed", "https://www.bookvoed.ru/search?q={}", ""),
    ("ja", "Kinokuniya", "", "https://www.kinokuniya.co.jp/f/dsg-01-{}"),
    ("ja", "Rakuten Books", "https://books.rakuten.co.jp/search?sitem={}", ""),
    ("ja", "Amazon.co.jp", "https://www.amazon.co.jp/s?k={}", ""),
    ("ko", "Kyobo", "https://search.kyobobook.co.kr/search?keyword={}", ""),
    ("ko", "Yes24", "https://www.yes24.com/Product/Search?query={}", ""),
    (
        "ko",
        "Aladin",
        "https://www.aladin.co.kr/search/wsearchresult.aspx?SearchWord={}",
        "",
    ),
    ("zh", "Books.com.tw", "https://search.books.com.tw/search/query/key/{}", ""),
    ("zh", "Kingstone", "https://www.kingstone.com.tw/search/key/{}", ""),
    ("zh", "Eslite", "https://www.eslite.com/Search?keyword={}", ""),
    ("zh", "Dangdang", "https://search.dangdang.com/?key={}", ""),
    ("hi te", "Amazon.in", "https://www.amazon.in/s?k={}", ""),
    ("hi te", "Flipkart", "https://www.flipkart.com/search?q={}", ""),
    ("hi te", "Bookswagon", "https://www.bookswagon.com/search-books/{}", ""),
    ("hi te", "Sapna", "https://www.sapnaonline.com/search?keyword={}", ""),
    ("ar", "Jamalon", "https://jamalon.com/ar/catalogsearch/result/?q={}", ""),
    ("ar", "Jarir", "https://www.jarir.com/sa-en/catalogsearch/result?search={}", ""),
    ("ar", "Amazon.ae", "https://www.amazon.ae/s?k={}", ""),
    ("ar", "Amazon.eg", "https://www.amazon.eg/s?k={}", ""),
    ("he", "Steimatzky", "https://www.steimatzky.co.il/catalogsearch/result/?q={}", ""),
];

pub struct Buy {
    pub store: &'static str,
    pub url: String,
    pub price: Option<Price>,
}

impl Buy {
    pub fn price_text(&self) -> String {
        let Some(price) = &self.price else { return String::new() };
        format!("{} {} ({})", price.amount, price.currency, day(price.fetched))
    }

    pub fn json(&self) -> Value {
        let price = self.price.as_ref().map(|price| {
            json!({"amount": price.amount, "currency": price.currency,
                "date": day(price.fetched)})
        });
        json!({"store": self.store, "url": self.url, "price": price})
    }
}

fn encode(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.trim().bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

pub fn day(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * of_year + 2) / 153;
    let date = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{date:02}")
}

pub fn fresh(price: &Price, now: u64) -> bool {
    price.fetched <= now + 86_400 && now.saturating_sub(price.fetched) < FRESH_SECONDS
}

pub fn buy(
    code: &str,
    isbn: Option<&str>,
    query: &str,
    prices: &[Price],
    now: u64,
) -> Vec<Buy> {
    let serves = |codes: &str| codes.split(' ').any(|known| known == code);
    let stores = STORES.iter().filter(|(codes, ..)| serves(codes));
    stores
        .filter_map(|&(_, store, search, product)| {
            let price =
                prices.iter().find(|price| price.store == store && fresh(price, now));
            let url = match (price, isbn) {
                (Some(price), _) => price.url.clone(),
                (None, Some(isbn)) if !product.is_empty() => product.replace("{}", isbn),
                (None, Some(isbn)) if !search.is_empty() => search.replace("{}", isbn),
                _ if search.is_empty() || query.trim().is_empty() => return None,
                _ => search.replace("{}", &encode(query)),
            };
            Some(Buy { store, url, price: price.cloned() })
        })
        .collect()
}

pub fn for_book(library: &Library, member: Member, prices: &[Price]) -> Vec<Buy> {
    let Some(book) = library.book(member) else { return Vec::new() };
    let author = book.authors.first().map(|author| author.name.as_str());
    let query = format!("{} {}", book.title, author.unwrap_or_default());
    let isbn = library.isbns(member).into_iter().next();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let stores =
        buy(library.code(member), isbn.as_deref(), &query, prices, now.as_secs());
    stores.into_iter().filter(|store| store.price.is_some()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn price(store: &str, fetched: u64) -> Price {
        Price {
            store: store.into(),
            amount: "12.00".into(),
            currency: "EUR".into(),
            url: "https://www.hoepli.it/libro/1984/9788804668237.html".into(),
            fetched,
        }
    }

    #[test]
    fn every_catalogue_language_has_stores_with_one_placeholder() {
        for code in builder::LANGUAGES {
            assert!(
                !buy(code, Some("9780000000002"), "Title", &[], 0).is_empty(),
                "{code}"
            );
        }
        for (codes, store, search, product) in STORES {
            for template in
                [search, product].into_iter().filter(|template| !template.is_empty())
            {
                assert!(template.starts_with("https://"), "{store}");
                assert_eq!(template.matches("{}").count(), 1, "{store}");
            }
            let known = |code: &str| builder::LANGUAGES.contains(&code);
            assert!(codes.split(' ').all(known), "{store}");
        }
    }

    #[test]
    fn isbn_pages_win_over_searches_and_titles_are_encoded() {
        let links = buy("it", Some("9788804668237"), "1984 Orwell", &[], 0);
        let url = |store: &str| {
            links.iter().find(|buy| buy.store == store).unwrap().url.clone()
        };
        assert_eq!(url("Hoepli"), "https://www.hoepli.it/libro/x/9788804668237.html");
        assert_eq!(url("IBS"), "https://www.ibs.it/search/?ts=as&query=9788804668237");
        let searched = buy("ja", None, "ノルウェイの森 & co", &[], 0);
        assert!(searched.iter().all(|buy| buy.store != "Kinokuniya"));
        let encoded = "%E3%83%8E%E3%83%AB%E3%82%A6%E3%82%A7%E3%82%A4%E3%81%AE%E6%A3%AE";
        assert!(searched[0].url.ends_with(&format!("sitem={encoded}%20%26%20co")));
        assert!(buy("xx", None, "Title", &[], 0).is_empty());
    }

    #[test]
    fn only_fresh_prices_are_shown_with_their_date() {
        let now = 1_797_000_000;
        let prices =
            [price("Hoepli", now - 86_400), price("Libraccio", now - 40 * 86_400)];
        let links = buy("it", Some("9788804668237"), "1984", &prices, now);
        let hoepli = links.iter().find(|buy| buy.store == "Hoepli").unwrap();
        assert_eq!(hoepli.url, prices[0].url);
        assert_eq!(hoepli.price_text(), "12.00 EUR (2026-12-10)");
        assert_eq!(hoepli.json()["price"]["date"], "2026-12-10");
        let libraccio = links.iter().find(|buy| buy.store == "Libraccio").unwrap();
        assert!(libraccio.price.is_none() && libraccio.price_text().is_empty());
        assert!(!fresh(&price("Hoepli", now + 7 * 86_400), now));
    }

    #[test]
    fn days_become_calendar_dates() {
        assert_eq!(day(0), "1970-01-01");
        assert_eq!(day(951_782_400), "2000-02-29");
        assert_eq!(day(1_797_000_000), "2026-12-11");
    }
}
