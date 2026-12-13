use crate::facts::Price;

const DAY: u64 = 86_400;
const FRESH: u64 = 30 * DAY;

/// Languages and the stores that sell books in them, the best known first.
const STORES: &[(&str, &str)] = &[
    ("en", "Bookshop.org"),
    ("en", "Barnes & Noble"),
    ("en", "Waterstones"),
    ("en", "Blackwell's"),
    ("en", "Powell's"),
    ("en", "Booktopia"),
    ("en", "Amazon"),
    ("de", "Thalia"),
    ("de", "Hugendubel"),
    ("de", "Osiander"),
    ("de", "Thalia.at"),
    ("de", "Orell Füssli"),
    ("de", "Ex Libris"),
    ("de", "Amazon.de"),
    ("fr", "Fnac"),
    ("fr", "Decitre"),
    ("fr", "Place des Libraires"),
    ("fr", "Les Libraires"),
    ("fr", "Cultura"),
    ("fr", "Renaud-Bray"),
    ("fr", "Amazon.fr"),
    ("es ca", "Casa del Libro"),
    ("es ca", "Todos tus libros"),
    ("es", "Fnac.es"),
    ("es ca", "La Central"),
    ("ca", "Abacus"),
    ("es", "Buscalibre"),
    ("es ca", "Amazon.es"),
    ("it", "IBS"),
    ("it", "laFeltrinelli"),
    ("it", "Mondadori Store"),
    ("it", "Libraccio"),
    ("it", "Hoepli"),
    ("it", "Amazon.it"),
    ("nl", "Bol.com"),
    ("nl", "Libris"),
    ("nl", "Athenaeum"),
    ("nl", "Amazon.nl"),
    ("pt", "Bertrand"),
    ("pt", "Wook"),
    ("pt", "Fnac.pt"),
    ("pt", "Travessa"),
    ("pt", "Amazon.com.br"),
    ("pl", "Empik"),
    ("pl", "TaniaKsiazka"),
    ("pl", "Czytam"),
    ("pl", "Matras"),
    ("pl", "Amazon.pl"),
    ("sv", "Adlibris"),
    ("sv", "Akademibokhandeln"),
    ("sv", "Bokus"),
    ("sv", "Amazon.se"),
    ("da", "Saxo"),
    ("da", "Bog & idé"),
    ("no", "Ark"),
    ("no", "Norli"),
    ("no", "Adlibris"),
    ("fi", "Adlibris"),
    ("fi", "Suomalainen Kirjakauppa"),
    ("fi", "Prisma"),
    ("et", "Rahva Raamat"),
    ("et", "Apollo"),
    ("lv", "Jāņa Rozes"),
    ("lv lt", "Mnogoknig"),
    ("lt", "Knygos.lt"),
    ("cs", "Knihy Dobrovský"),
    ("cs", "Martinus"),
    ("hu", "Bookline"),
    ("ro", "Libris"),
    ("ro", "Elefant"),
    ("ro", "Cărturești"),
    ("hr", "Hoću knjigu"),
    ("hr", "Knjiga.hr"),
    ("sr", "Vulkan"),
    ("sr", "Knjižara.com"),
    ("bg", "Helikon"),
    ("bg", "Ciela"),
    ("el", "Public"),
    ("tr", "D&R"),
    ("tr", "BKM Kitap"),
    ("tr", "idefix"),
    ("tr", "Amazon.com.tr"),
    ("uk", "Yakaboo"),
    ("uk", "Nash Format"),
    ("ru", "Labirint"),
    ("ru", "Bookvoed"),
    ("ja", "Kinokuniya"),
    ("ja", "Rakuten Books"),
    ("ja", "Amazon.co.jp"),
    ("ko", "Kyobo"),
    ("ko", "Yes24"),
    ("ko", "Aladin"),
    ("zh", "Books.com.tw"),
    ("zh", "Kingstone"),
    ("zh", "Eslite"),
    ("zh", "Dangdang"),
    ("hi te", "Amazon.in"),
    ("hi te", "Flipkart"),
    ("hi te", "Bookswagon"),
    ("hi te", "Sapna"),
    ("ar", "Jamalon"),
    ("ar", "Jarir"),
    ("ar", "Amazon.ae"),
    ("ar", "Amazon.eg"),
    ("he", "Steimatzky"),
];

pub struct Offer<'a> {
    pub store: &'static str,
    pub price: &'a Price,
}

impl Offer<'_> {
    pub fn date(&self) -> String {
        date(self.price.fetched)
    }
}

/// The stores of a language with a price found within the last 30 days.
pub fn offers<'a>(code: &str, prices: &'a [Price], now: u64) -> Vec<Offer<'a>> {
    let stores = STORES.iter();
    let stores = stores.filter(|(codes, _)| codes.split(' ').any(|known| known == code));
    let offers = stores.filter_map(|&(_, store)| {
        let price = prices.iter().find(|price| {
            let is_fresh = price.fetched <= now + DAY && now < price.fetched + FRESH;
            price.store == store && is_fresh
        });
        Some(Offer { store, price: price? })
    });
    offers.collect()
}

fn date(seconds: u64) -> String {
    let days = (seconds / DAY) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524
        - day_of_era / 146_096)
        / 365;
    let day_of_year =
        day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fresh_prices_of_known_stores_are_offered() {
        let price = |store: &str, fetched| Price {
            store: store.into(),
            amount: "12.00".into(),
            currency: "EUR".into(),
            url: "https://www.hoepli.it/libro/1984/9788804668237.html".into(),
            fetched,
        };
        let now = 1_797_000_000;
        let prices = [
            price("Hoepli", now - DAY),
            price("Libraccio", now - 40 * DAY),
            price("Thalia", now),
        ];
        let offers = offers("it", &prices, now);
        assert_eq!(offers.len(), 1);
        assert_eq!(
            (offers[0].store, offers[0].date().as_str()),
            ("Hoepli", "2026-12-10")
        );
    }

    #[test]
    fn seconds_become_dates() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(951_782_400), "2000-02-29");
    }
}
