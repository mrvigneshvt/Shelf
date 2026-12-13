use crate::dumps::{
    Authors, Book, FLAG_COVER, FLAG_ISBN, FLAG_PUBLISHER, FLAG_READABLE, FLAG_SCAN,
};
use crate::dumps::{Facts, Isbns, Signal, TitleRecord, Titles};
use crate::indic::indic_script;
use crate::libraries::{self, is_open_library};
use crate::parallel;
use crate::release::State;
use crate::search::{
    HANGUL, is_arabic, is_cyrillic, is_devanagari, is_greek, is_hebrew, is_telugu,
};
pub use crate::search::{is_cjk, is_kana, tokenize};
use crate::{LANGUAGE_COUNT, LANGUAGES};
use std::collections::HashMap;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

pub const DESCRIPTION_MIN_SCORE: f32 = 400.0;
pub const MAX_SERIES_MEMBERS: usize = 40;
pub const SUBTITLE_SEPARATOR: char = '\u{1f}';
pub const OTHER_LANGUAGE: u64 = 1 << 63;

pub const MIN_SCORE: f32 = 150.0;
const NATIVE_BONUS: f32 = 300.0;
const NATIVE_FIRST: [&str; 2] = ["te", "hi"];
const MAX_TITLE_BYTES: usize = 160;
const ARTICLE_SHARE: usize = 4;
const FOREIGN_TITLE_WORDS: usize = 3;
const DESCRIPTION_TARGET: usize = 480;
const DESCRIPTION_LIMIT: usize = 1000;
const MAX_TAG_BYTES: usize = 400;
const MIN_DESCRIPTION_BYTES: usize = 20;
const MIN_DESCRIPTION_WORDS: usize = 4;
const TITLE_MENTION_POINTS: i64 = 200;
const CONTENTS_SEPARATORS: usize = 3;
const CONTENTS_PENALTY: i64 = 600;
const UNFINISHED_BYTES: i64 = 100;
const UNFINISHED_PENALTY: i64 = 700;
const REPEATED_PHRASE_WORDS: usize = 6;
const MAX_PHRASE_REPEATS: usize = 3;
const MIN_SENTENCE_KEPT_BYTES: usize = 80;
const JUDGED_HEAD_BYTES: usize = 40;
const MIN_PARAGRAPH_BYTES: usize = 60;
const SHORT_LEAD_BYTES: usize = 200;
const MAX_SHOUTED_SHARE: f32 = 0.7;
const COVER_REACH_POINTS: [(u32, i32); 4] =
    [(20_000, 25), (5_000, 20), (1_000, 15), (100, 8)];
const MODERN_EDITION: u16 = 1975;
const VOLUME_LABELS: [&str; 6] = ["Band", "Bd.", "Buch", "Teil", "Folge", "Book"];
const EDITION_TAGS: [&str; 2] = ["(german edition)", "(deutsche ausgabe)"];
const ABBREVIATIONS: [&str; 5] = ["etc", "ltd", "inc", "usw", "bzw"];
const COVER_EDITION_POINTS: [(u16, i32); 5] =
    [(2010, 15), (2000, 10), (1990, 5), (MODERN_EDITION, 0), (1, -30)];
const COVER_READER_POINTS: [(u16, i32); 4] = [(100, 25), (30, 18), (10, 12), (3, 6)];
const COVER_CURATED_POINTS: i32 = 40;
const COVER_TITLE_POINTS: i32 = 20;
const COVER_SPECIAL_PENALTY: i32 = 25;
const COVER_SCAN_PENALTY: i32 = 20;
const COVER_LISTED_POINTS: i32 = 10;

const PLACEHOLDER_DESCRIPTIONS: &[&str] = &[
    "this is a duplicate",
    "this work:",
    "redirected to",
    "duplicate of",
    "book digitized by google",
    "legends of dune",
    "amazon.com review",
];

const LOW_CONTENT_PREFIXES: &[&str] = &[
    "carnet de notes",
    "carnet de mots de passe",
    "diabetes tagebuch",
    "diabetes-tagebuch",
    "schulheft",
    "kalender 20",
    "adult coloring",
    "goal planner",
    "password book",
    "password log",
    "blank lined",
];
const LOW_CONTENT_TITLES: &[&str] =
    &["notebook", "planner", "carnet", "cuaderno", "notizbuch"];
const JUNK_TITLES: &[&str] =
    &["hardcover", "paperback", "special edition", "edition", "untitled"];
const NOISE_WORDS: &[&str] = &[
    "imported",
    "paperback",
    "hardcover",
    "książka",
    "ksiazka",
    "microform",
    "polish text",
    "korean translation",
    "sic",
    "audiobook",
    "large print",
    "bestselling backlist",
    "texte imprimé",
];
/// Words that count or describe an edition at the end of a title, the latter ones only
/// after a separator.
const EDITION_COUNTS: &[&str] = &[
    "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth",
    "eleventh", "twelfth", "revised", "updated", "expanded", "enlarged",
];
const EDITION_REMARKS: &[&str] = &[
    "first",
    "new",
    "international",
    "global",
    "special",
    "and",
    "&",
    "fully",
    "completely",
];
/// Words that make a bracket after a title a remark about the edition, the latter ones
/// also at the end of a compound.
const EDITION_WORDS: [&str; 7] =
    ["edition", "édition", "edición", "edicion", "edição", "edicao", "edizione"];
const EDITION_ENDINGS: [&str; 4] = ["ausgabe", "utgåva", "utgave", "udgave"];
const VOLUME_WORDS: &[&str] =
    &["book", "bk", "bk.", "vol", "vol.", "volume", "no.", "part"];

const TAIL_MARKERS: &[&str] = &[
    "-- back cover",
    "- back cover",
    "--back cover",
    "-- from the publisher",
    "-- publisher description",
    "-- provided by publisher",
    "-- amazon.com",
    "-- goodreads",
];

const JUNK_MARKERS: &[&str] = &[
    "about the author",
    "praise for",
    "translation of",
    "includes index",
    "includes bibliographical",
    "originally published",
    "table of contents",
    "contents:",
    "publisher's note",
    "back cover",
    "source:",
    "wikipedia entry",
];
const SHORT_COMMENT_BYTES: usize = 300;
const TERSE_COMMENT_BYTES: usize = 100;
const QUOTE_MARKS: [char; 6] = ['"', '\u{201c}', '\u{201d}', '\u{201e}', '«', '»'];

const READER_OPENINGS: &[&str] = &[
    " this book is about ",
    " this book was about ",
    " the book is about ",
    " this story is about ",
    " this is about ",
    " it is about ",
    " its about ",
    " it s about ",
];

const READER_VERDICTS: &[&str] = &[
    " must read ",
    " must have ",
    " recommend it ",
    " recommend this ",
    " i recommend ",
    " i highly recommend ",
    " i would recommend ",
    " favorite book ",
    " favourite book ",
    " best book ",
    " great read ",
    " good read ",
    " great book ",
    " good book ",
    " nice book ",
    " awesome book ",
    " amazing book ",
    " five stars ",
    " 5 stars ",
    " i love ",
    " i loved ",
    " i like ",
    " i liked ",
    " i enjoyed ",
    " i hated ",
    " i really ",
    " i want to ",
    " i need ",
    " i wish ",
    " i hope ",
    " i read ",
    " i just ",
    " i think ",
    " my copy ",
    " loved it ",
    " worth reading ",
    " in my opinion ",
    " page turner ",
    " well written ",
    " this book is amazing ",
    " this book is great ",
    " this book is good ",
    " this book is awesome ",
    " this book is the best ",
    " this is a good ",
    " this is a great ",
    " this is an amazing ",
    " it is a good ",
    " it is a great ",
    " very good ",
    " so good ",
    " very boring ",
    " very funny ",
    " so funny ",
    " is cool ",
    " is awesome ",
    " verry ",
];

const JUDGED_WORDS: usize = 25;
const MIN_STOP_WORD_SHARE: f32 = 0.05;
const MAX_STOP_WORD_BYTES: usize = 16;

pub const SOURCE_LANGUAGES: [&str; 33] = [
    "en", "de", "fr", "es", "et", "sv", "pl", "cs", "ko", "fi", "ja", "lv", "pt", "ru",
    "it", "te", "hi", "zh", "nl", "da", "no", "hu", "ro", "tr", "hr", "ca", "el", "uk",
    "bg", "sr", "ar", "he", "lt",
];

const STOP_WORDS: [&str; SOURCE_LANGUAGES.len()] = [
    "the and of to in is that it was for with as his her he she on but not you this \
     are at by from have had they all one their who been will would there what when \
     which him them",
    "der die das und ist nicht sich auf dem den ein eine einer eines im auch werden \
     wird als aus mit zum zur von bei nach über wie sie er ich wir sein seine hat \
     haben wurde oder zu",
    "le les une est dans pour qui sur avec pas plus ce ses cette ils nous au aux du \
     elle mais ou sont être été par lui leur je il avait",
    "el los las que por con para del su sus como pero este esta es al lo más fue \
     sobre entre también cuando muy hay ya",
    "ja ning ei see kui oli mis aga oma nii siis seda kes või veel mida kõik tema nad \
     meie pole olen olid oleks nagu ainult juba väga",
    "och är inte till av ett från efter vid när hennes hade hon säger blev skulle \
     mot jag",
    "się jest przez są był była było oraz tylko już ich jego jej który która które gdy \
     dla bardzo może",
    "jsem pro jako není jsou byl byla bylo jeho její které který také když při jsme \
     však nebo kteří ve svých své svou jejich aby této tento tato mezi až už jen či",
    "",
    "että hän mutta kun niin jos tai myös kuin ovat olla mitä joka jotka sen hänen \
     ole",
    "",
    "arī viņš viņa viņi līdz pēc bija būs tika tiek savu",
    "não uma os com dos são foi ele ela seu sua seus suas ao pelo pela pelos pelas \
     também muito já está têm quando sem nas num numa isso esse essa mesmo ainda depois \
     onde",
    "и в во на не с со по из к ко у за от до о об что это как его она они был была \
     было были для или если уже только когда \
     ещё даже меня тебя себя который которая которые очень потом теперь",
    "gli che di sono alla del della nel nella delle dei degli per non più come questo \
     questa anche suo suoi sue hanno molto tra fra dopo essere stato stata",
    "",
    "",
    "",
    "het een van dat zijn niet wordt naar voor ook maar deze wij zij hun werd waren \
     heeft hebben geen door met bij uit over zich ik",
    "og ikke til på ved når hvor også eller jeg hun fra af hendes havde bliver blev mod \
     efter hvad noget nogle nogen uden mellem gennem været meget sig ud",
    "og ikke til på ved når hvor også eller jeg hun fra av hennes hadde blir ble mot \
     etter hva noe noen uten mellom gjennom vært mye seg deg å ikkje frå eit kva berre",
    "és hogy nem egy az csak már vagy még azt aki amely után között \
     szerint pedig mert majd minden lesz ezt olyan így úgy akkor hanem valamint ebben",
    "și şi în din pentru sau sunt sînt este lui cu pe după despre fără între prin \
     când să această acest foarte fost către dintre până decât numai",
    "ve bir bu için ile olarak çok daha gibi kadar sonra olan değil ise veya ancak \
     bütün tüm zaman önce göre kendi arasında tarafından üzerine karşı nasıl çünkü \
     bile sadece artık hiç böyle oldu olduğu onun onlar",
    "koji koja koje kao što ili bio bila biti će kada već samo još kako tako sve \
     nakon između prema kroz tijekom također tko gdje uvijek vrijeme nije nisu zbog \
     iako jer više godine njegov njegova njezin njihov ovaj",
    "amb és són més aquest aquesta dels pel pels també molt quan després això \
     seva seves perquè així només el les del per com",
    "και το του της την τον των στο στη στην στον από για με που δεν είναι ένα μια οι \
     τα σε ως θα να ένας αυτό πως μας",
    "і й та у в на за з до про не що як це він вона вони його її або але якщо вже \
     тільки коли ще навіть \
     який яка які дуже потім тепер від між під було були буде також щоб",
    "и на в с за от до по не се са като към през това че който която които след във \
     със той тя беше бяха още \
     ако когато защото",
    "и у је да се на за од са су као што или али који која које био била бити ће \
     када већ само још како тако све након између према кроз gde vreme uvek takođe",
    "في من على إلى عن أن هذا هذه التي الذي كان ما لا هو هي مع كل بين قد لم أو ثم بعد \
     عند",
    "של את על לא הוא היא זה אל עם כי גם או אם כל מה אני היה אבל רק עוד בין אחרי לפני",
    "yra kaip jis jie buvo bus apie prie nuo iki savo labai kuris kuri",
];

/// Function words of other languages in `STOP_WORDS` that titles of a language use at
/// least a fifth as often, counted in Open Library editions.
const SHARED_WORDS: [(&str, &str); 14] = [
    ("en", "over plus non see bus pole bio come sue per"),
    ("de", "in was es her will waren"),
    ("fr", "que entre non"),
    ("es", "mis está"),
    ("it", "il in le al con all lo sua su bio tema"),
    ("pt", "para das as sobre que por como ou mais entre este"),
    ("nl", "in der den is als was er wie"),
    ("sv", "den på ved eller per"),
    ("pl", "jako nad je"),
    ("fi", "ja on ei alla"),
    ("da", "for den er over"),
    ("no", "for den er over"),
    ("tr", "para din iki"),
    ("ca", "al las seda"),
];

const ENGLISH_SMALL_WORDS: [&str; 16] = [
    "a", "an", "and", "as", "at", "but", "by", "for", "from", "in", "of", "on", "or",
    "the", "to", "with",
];

/// Capital letters in one word that make a title shouted instead of capitalized.
const SHOUTED_LETTERS: usize = 4;

/// Words written small inside titles of languages that only capitalize names.
const SMALL_WORDS: [(&str, &str); 5] = [
    (
        "fr",
        "le la les un une de du des et ou en au aux à dans sur pour par avec sans \
            qui que elle il",
    ),
    ("es", "el la los las un una de del y e o en a al con por para sin que su sus"),
    (
        "it",
        "il lo la i gli le un una di del della dei delle degli da dal e o in nel \
            nella con per su che non",
    ),
    ("pt", "o a os as um uma de do da dos das e ou em no na nos nas com por para que"),
    ("ca", "el la els les un una de del dels i o en a al amb per que"),
];

const CYRILLIC_LETTERS: [(&str, Option<&str>); 4] =
    [("ўѓќѕ", None), ("ђјљњћџ", Some("sr")), ("іїєґ", Some("uk")), ("ыэё", Some("ru"))];
const SOFT_VOWELS: &str = "еёюя";
const GREEK_UNACCENTED_LETTERS: usize = 6;
const OTHER_ARABIC_SCRIPT_LETTERS: &str = "پچژگکیٹڈڑےںھہەێۆڵڕټډړښ";

type Script = fn(&str) -> bool;

const OWN_SCRIPTS: [(&str, Script); 12] = [
    ("ko", is_mostly_hangul),
    ("ja", is_mostly_japanese),
    ("ru", is_mostly_cyrillic),
    ("te", is_mostly_telugu),
    ("hi", is_mostly_devanagari),
    ("zh", is_mostly_chinese),
    ("el", is_mostly_greek),
    ("uk", is_mostly_cyrillic),
    ("bg", is_mostly_cyrillic),
    ("sr", is_mostly_cyrillic),
    ("ar", is_mostly_arabic),
    ("he", is_mostly_hebrew),
];

const KINDRED_LANGUAGES: [(&str, &str); 3] = [("et", "fi"), ("da", "no"), ("hr", "sr")];

const BAD_TITLE_PREFIXES: &[&str] = &[
    "annual report",
    "proceedings of",
    "hearings before",
    "bulletin of",
    "report of the",
    "reports of the",
    "journal of the",
    "transactions of",
    "catalogue of",
    "catalog of",
    "index to",
    "bibliography of",
    "abstracts of",
    "statistical",
    "summary of ",
    "summary and analysis of",
    "summary & analysis of",
    "study guide for ",
    "study guide to ",
    "fiche de lecture",
    "guía de lectura de",
];
const STUDY_AIDS: &[&str] = &[
    "lektürehilfe",
    "lektüreschlüssel",
    "königs erläuterungen",
    "interpretationshilfe",
    "sparknotes",
    "cliffsnotes",
];

const COLLECTION_MARKERS: &[&str] = &[
    "bundle",
    "box set",
    "boxed set",
    "box-set",
    "slipcase",
    "omnibus",
    "bind-up",
    "complete series",
    "complete collection",
    "complete novels",
    "complete saga",
    "complete works",
    "collected works",
    "collected novels",
    "books collection",
    "book collection",
    "book set",
    "books set",
    "volume set",
    "volumes set",
    "trilogy",
    "tetralogy",
    "quartet set",
    "schuber",
    "sammelband",
    "gesamtausgabe",
    "gesamtwerk",
    "gesamtausgaben",
    "trilogie",
    "coffret",
    "intégrale",
    "integrale",
    "estuche",
    "colección completa",
    "obras completas",
    "œuvres complètes",
    "oeuvres completes",
];

const PRINT_ON_DEMAND: &[&str] = &[
    "book on demand",
    "books on demand",
    "print on demand",
    "createspace",
    "independently published",
    "valdebooks",
    "bibliolife",
    "bibliobazaar",
    "kessinger",
    "nabu press",
    "general books",
    "dodo press",
    "hansebooks",
    "hardpress",
    "hard press",
    "indypublish",
    "book jungle",
    "filiquarian",
    "creative media partners",
    "simon & brown",
    "icon classics",
    "icon group",
    "librivox",
    "blurb",
    "ad classic",
    "xist publishing",
    "readhowyouwant",
    "engage books",
    "start publishing",
    "ebookslib",
    "floating press",
    "wilder publications",
    "prakash book depot",
    "editorium",
    "standard publications",
    "benediction classics",
    "bibliotech press",
    "mizzou publishing",
    "fredonia",
    "forgotten books",
    "franklin classics",
    "wentworth press",
    "trieste publishing",
    "sagwan press",
    "andesite press",
    "palala press",
    "arkose press",
    "scholar's choice",
    "books llc",
    "alpha edition",
    "lector house",
    "outlook verlag",
    "lulu",
    "echo library",
    "tredition",
    "salzwasser",
    "hofenberg",
    "good press",
    "e-artnow",
    "musaicum",
    "digireads",
    "1st world library",
    "read books",
    "hachette livre",
    "adegi graphics",
    "aegitas",
    "sharp ink",
];

pub const TARGET_CODES: [&str; LANGUAGE_COUNT] = [
    "eng", "ger", "fre", "spa", "est", "swe", "pol", "cze", "kor", "fin", "jpn", "lav",
    "por", "rus", "ita", "tel", "hin", "chi", "dut", "dan", "nor", "hun", "rum", "tur",
    "hrv", "cat", "gre", "ukr", "bul", "srp", "ara", "heb", "lit",
];

const LANGUAGE_CODES: [&str; 35] = [
    "eng", "ger", "fre", "spa", "ita", "rus", "por", "dut", "jpn", "chi", "pol", "swe",
    "ara", "heb", "cze", "dan", "nor", "fin", "tur", "kor", "gre", "hun", "lat", "ind",
    "est", "lav", "lit", "tel", "hin", "rum", "hrv", "cat", "ukr", "bul", "srp",
];

const LANGUAGE_ALIASES: [(&str, &str); 4] =
    [("nob", "nor"), ("nno", "nor"), ("scr", "hrv"), ("scc", "srp")];

const UDC_LANGUAGES: [(&str, &str); 32] = [
    ("821.111", "eng"),
    ("821.112.2", "ger"),
    ("821.113.6", "swe"),
    ("821.131.1", "ita"),
    ("821.133.1", "fre"),
    ("821.134.2", "spa"),
    ("821.134.3", "por"),
    ("821.161.1", "rus"),
    ("821.162.1", "pol"),
    ("821.162.3", "cze"),
    ("821.172", "lit"),
    ("821.174", "lav"),
    ("821.511.111", "fin"),
    ("821.511.113", "est"),
    ("821.521", "jpn"),
    ("821.531", "kor"),
    ("821.581", "chi"),
    ("821.112.5", "dut"),
    ("821.113.4", "dan"),
    ("821.113.5", "nor"),
    ("821.511.141", "hun"),
    ("821.135.1", "rum"),
    ("821.512.161", "tur"),
    ("821.163.42", "hrv"),
    ("821.134.1", "cat"),
    ("821.163.6", "slv"),
    ("821.14", "gre"),
    ("821.161.2", "ukr"),
    ("821.163.2", "bul"),
    ("821.163.41", "srp"),
    ("821.411.21", "ara"),
    ("821.411.16", "heb"),
];

const ISBN_GROUPS: [(&str, usize); 66] = [
    ("9780", 0),
    ("9781", 0),
    ("9798", 0),
    ("9783", 1),
    ("9782", 2),
    ("97910", 2),
    ("97884", 3),
    ("978607", 3),
    ("978612", 3),
    ("978628", 3),
    ("978631", 3),
    ("978950", 3),
    ("978956", 3),
    ("978958", 3),
    ("978968", 3),
    ("978970", 3),
    ("978987", 3),
    ("9789972", 3),
    ("9789974", 3),
    ("9789916", 4),
    ("9789949", 4),
    ("9789985", 4),
    ("97891", 5),
    ("97883", 6),
    ("97880", 7),
    ("97889", 8),
    ("97911", 8),
    ("978951", 9),
    ("978952", 9),
    ("9789935", 9),
    ("9784", 10),
    ("9789934", 11),
    ("9789984", 11),
    ("978972", 12),
    ("978989", 12),
    ("97885", 12),
    ("97865", 12),
    ("9785", 13),
    ("97888", 14),
    ("97912", 14),
    ("9787", 17),
    ("978957", 17),
    ("978986", 17),
    ("978626", 17),
    ("978962", 17),
    ("978988", 17),
    ("97890", 18),
    ("97894", 18),
    ("97887", 19),
    ("97882", 20),
    ("978963", 21),
    ("978615", 21),
    ("978973", 22),
    ("978606", 22),
    ("978630", 22),
    ("978975", 23),
    ("978605", 23),
    ("978625", 23),
    ("978953", 24),
    ("978960", 26),
    ("978618", 26),
    ("978966", 27),
    ("978617", 27),
    ("978954", 28),
    ("978619", 28),
    ("978965", 31),
];

const ISBN_BASE: u64 = 978_000_000_000;
const ISBN_KEYS: u32 = 2_000_000_000;

const FOREIGN_ISBN_GROUPS: [&str; 17] = [
    "9784", "9785", "9786", "9787", "97880", "97881", "97882", "97883", "97885", "97886",
    "97887", "97888", "97889", "9789", "97911", "97912", "97913",
];

static STOP_WORD_LANGUAGES: LazyLock<HashMap<&'static str, u64>> = LazyLock::new(|| {
    let mut languages = HashMap::new();
    for (language, list) in STOP_WORDS.iter().enumerate() {
        for word in list.split_whitespace() {
            *languages.entry(word).or_default() |= 1 << language;
        }
    }
    languages
});

pub struct Traits {
    pub has_author: bool,
    pub good_title: bool,
    pub has_subjects: bool,
    pub bad_subject: bool,
    pub has_description: bool,
    pub has_cover: bool,
}

pub fn is_eligible(
    traits: &Traits,
    facts: &Facts,
    signal: &Signal,
    language: usize,
) -> bool {
    let readers = signal.readers();
    let named = traits.has_author && traits.good_title;
    let scanned = NATIVE_FIRST.contains(&LANGUAGES[language]) && facts.has(FLAG_SCAN);
    let published = facts.language_editions[language] > 0
        && facts.has(FLAG_READABLE)
        && (facts.has(FLAG_ISBN) || readers > 0 || scanned);
    let described = traits.has_subjects || readers > 0 || scanned;
    let wanted = readers > 0
        || facts.has(FLAG_COVER)
        || traits.has_cover
        || facts.editions >= 2
        || scanned;
    let junk = traits.bad_subject && readers < 3;
    let translated = facts.translated_languages & 1 << language != 0;
    let popular = score(traits, facts, signal, language) >= MIN_SCORE
        || translated && best_score(traits, facts, signal) >= MIN_SCORE;
    named && published && described && wanted && !junk && popular
}

fn best_score(traits: &Traits, facts: &Facts, signal: &Signal) -> f32 {
    let published = (0..LANGUAGE_COUNT).filter(|&at| facts.language_editions[at] > 0);
    let scores = published.map(|language| score(traits, facts, signal, language));
    scores.fold(0.0, f32::max)
}

pub fn score(traits: &Traits, facts: &Facts, signal: &Signal, language: usize) -> f32 {
    let attention =
        3.0 * signal.finished as f32 + 2.0 * signal.reading as f32 + signal.want as f32;
    let language_editions = facts.language_editions[language] as f32;
    let mut score = 100.0 * attention.ln_1p()
        + 60.0 * (signal.ratings as f32).ln_1p()
        + 20.0 * (facts.editions as f32).ln_1p()
        + 30.0 * language_editions.ln_1p()
        + 45.0 * (facts.language_count().max(1) as f32).ln();
    if signal.ratings >= 5 {
        score += 18.0 * (signal.mean_rating() - 3.6);
    }
    if is_native_only(facts, language) {
        score += NATIVE_BONUS;
    }
    let bonuses = [
        (facts.has(FLAG_COVER) || traits.has_cover, 30.0),
        (traits.has_description, 22.0),
        (traits.has_subjects, 15.0),
        (facts.has(FLAG_ISBN), 10.0),
        (facts.has(FLAG_PUBLISHER), 8.0),
        (facts.first_year >= 1950, 6.0),
    ];
    score
        + bonuses
            .iter()
            .filter(|(earned, _)| *earned)
            .map(|(_, bonus)| bonus)
            .sum::<f32>()
}

fn language_code(key: &str) -> &str {
    let code = key.rsplit('/').next().unwrap_or(key);
    let alias = LANGUAGE_ALIASES.iter().find(|(alias, _)| *alias == code);
    alias.map_or(code, |&(_, known)| known)
}

fn is_native_only(facts: &Facts, language: usize) -> bool {
    NATIVE_FIRST.contains(&LANGUAGES[language])
        && facts.languages == language_bit(TARGET_CODES[language])
}

pub fn language_bit(key: &str) -> u64 {
    LANGUAGE_CODES
        .iter()
        .position(|&known| known == language_code(key))
        .map_or(OTHER_LANGUAGE, |bit| 1 << bit)
}

pub fn target_language(key: &str) -> Option<usize> {
    TARGET_CODES.iter().position(|&known| known == language_code(key))
}

pub fn edition_title(title: &str, subtitle: &str) -> String {
    let (title, subtitle) =
        (&libraries::sanitized(title), &libraries::sanitized(subtitle));
    if title.len() > MAX_TITLE_BYTES {
        return String::new();
    }
    if subtitle.is_empty() || subtitle.len() > MAX_TITLE_BYTES {
        return title.to_string();
    }
    let labelled = format!("{title}{SUBTITLE_SEPARATOR}{subtitle}");
    let fits = labelled.len() <= usize::from(u8::MAX);
    if fits { labelled } else { title.to_string() }
}

pub fn publisher_name(text: &str) -> String {
    let name = text.trim().trim_end_matches([',', ':', ';', '/', ' ']);
    let unknown = name.starts_with('[') || name.eq_ignore_ascii_case("s.n.");
    if unknown { String::new() } else { name.to_string() }
}

pub fn is_reprinter(publisher: &str) -> bool {
    let lowered = publisher.to_ascii_lowercase();
    PRINT_ON_DEMAND.iter().any(|reprinter| lowered.contains(reprinter))
}

fn normalized_isbn(isbn: &str) -> Option<String> {
    let digits: String = isbn.chars().filter(char::is_ascii_digit).collect();
    let normalized = if digits.len() == 10 { format!("978{digits}") } else { digits };
    (normalized.len() == 13).then_some(normalized)
}

fn has_valid_check_digit(isbn13: &str) -> bool {
    let weights = [1, 3].into_iter().cycle();
    let digits = isbn13.bytes().map(|byte| u32::from(byte.wrapping_sub(b'0')));
    let sum: u32 = digits.zip(weights).map(|(digit, weight)| digit * weight).sum();
    isbn13.bytes().all(|byte| byte.is_ascii_digit()) && sum.is_multiple_of(10)
}

pub fn isbn13(key: u32) -> String {
    let twelve = (ISBN_BASE + u64::from(key)).to_string();
    let weights = [1, 3].into_iter().cycle();
    let digits = twelve.bytes().map(|byte| u32::from(byte - b'0'));
    let sum: u32 = digits.zip(weights).map(|(digit, weight)| digit * weight).sum();
    format!("{twelve}{}", (10 - sum % 10) % 10)
}

pub fn isbn_key(isbn: &str) -> Option<u32> {
    let cleaned: String = isbn.chars().filter(char::is_ascii_alphanumeric).collect();
    let twelve = match cleaned.len() {
        10 => format!("978{}", &cleaned[..9]),
        13 if has_valid_check_digit(&cleaned) => cleaned[..12].to_string(),
        _ => return None,
    };
    let key = twelve.parse::<u64>().ok()?.checked_sub(ISBN_BASE)?;
    u32::try_from(key).ok().filter(|&key| key < ISBN_KEYS)
}

pub fn isbn_language(isbn: &str) -> Option<usize> {
    let normalized = normalized_isbn(isbn)?;
    ISBN_GROUPS
        .iter()
        .find(|(prefix, _)| normalized.starts_with(prefix))
        .map(|&(_, language)| language)
}

pub fn is_foreign_isbn(isbn: &str) -> bool {
    normalized_isbn(isbn).is_some_and(|normalized| {
        FOREIGN_ISBN_GROUPS.iter().any(|prefix| normalized.starts_with(prefix))
    })
}

fn is_address_or_number(title: &str) -> bool {
    let digits = title.chars().filter(char::is_ascii_digit).count();
    let numeric = title.chars().all(|c| c.is_ascii_digit() || "- xX".contains(c));
    title.starts_with("www.") || title.starts_with("http") || numeric && digits >= 9
}

pub fn is_bad_title(title: &str) -> bool {
    let lowered = title.trim().to_ascii_lowercase();
    let low_content = LOW_CONTENT_TITLES.contains(&lowered.as_str())
        || LOW_CONTENT_PREFIXES.iter().any(|prefix| lowered.starts_with(prefix));
    if JUNK_TITLES.contains(&lowered.as_str())
        || low_content
        || is_address_or_number(&lowered)
    {
        return true;
    }
    let listed = BAD_TITLE_PREFIXES.iter().any(|prefix| lowered.starts_with(prefix));
    let study_aid = STUDY_AIDS.iter().any(|marker| lowered.contains(marker));
    listed || study_aid || is_collection_title(&lowered)
}

fn is_collection_title(lowered: &str) -> bool {
    COLLECTION_MARKERS.iter().any(|marker| lowered.contains(marker))
        || has_volume_range(lowered)
}

fn is_volume_range(token: &str) -> bool {
    let Some((first, last)) = token.split_once(['-', '–', '—']) else {
        return false;
    };
    let bounds = first.parse::<u16>().ok().zip(last.parse::<u16>().ok());
    bounds.is_some_and(|(first, last)| {
        first >= 1 && last > first && last <= MAX_SERIES_MEMBERS as u16
    })
}

fn has_volume_range(title: &str) -> bool {
    let compact: String = title.chars().filter(|c| !c.is_whitespace()).collect();
    compact
        .split(|c: char| !c.is_ascii_digit() && !matches!(c, '-' | '–' | '—'))
        .any(is_volume_range)
}

pub const ENTITIES: [(&str, &str); 7] = [
    ("&amp;", "&"),
    ("&lt;", "<"),
    ("&gt;", ">"),
    ("&quot;", "\""),
    ("&apos;", "'"),
    ("&#39;", "'"),
    ("&nbsp;", " "),
];

fn is_link_definition(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with('[') && line.contains("]:")
}

fn is_subject_list(text: &str) -> bool {
    let dashes = text.matches(" -- ").count();
    dashes >= 2 || (dashes == 1 && text.matches(';').count() >= 2)
}

fn is_tag_start(character: char) -> bool {
    character.is_ascii_alphabetic() || character == '/'
}

fn without_tags(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        let tag = &rest[start..];
        let end = tag.find('>').filter(|&end| end <= MAX_TAG_BYTES);
        let opens_tag = tag[1..].starts_with(is_tag_start);
        let Some(end) = end.filter(|_| opens_tag) else {
            cleaned.push_str(&rest[..start + 1]);
            rest = &rest[start + 1..];
            continue;
        };
        cleaned.push_str(&rest[..start]);
        rest = &tag[end + 1..];
    }
    cleaned + rest
}

fn without_citations(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        let end = rest[start..].find(']').map(|end| start + end);
        let marker = end.filter(|&end| {
            let inside = &rest[start + 1..end];
            !inside.is_empty() && inside.bytes().all(|byte| byte.is_ascii_digit())
        });
        let Some(end) = marker else {
            cleaned.push_str(&rest[..start + 1]);
            rest = &rest[start + 1..];
            continue;
        };
        cleaned.push_str(&rest[..start]);
        rest = &rest[end + 1..];
    }
    cleaned + rest
}

fn without_links(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        let label_end = rest[start..].find(']').map(|end| start + end);
        let Some(label_end) = label_end else { break };
        let target = rest[label_end + 1..].starts_with(['(', '[']);
        let closing = if rest[label_end + 1..].starts_with('(') { ')' } else { ']' };
        let end = target
            .then(|| rest[label_end..].find(closing))
            .flatten()
            .map(|end| label_end + end);
        let Some(end) = end else {
            cleaned.push_str(&rest[..label_end + 1]);
            rest = &rest[label_end + 1..];
            continue;
        };
        let image = rest[..start].ends_with('!');
        cleaned.push_str(&rest[..start - usize::from(image)]);
        if !image {
            cleaned.push_str(&rest[start + 1..label_end]);
        }
        rest = &rest[end + 1..];
    }
    cleaned + rest
}

fn without_urls(text: &str) -> String {
    let words = text.split(' ').filter(|word| {
        let bare = word.trim_start_matches(['(', '<']);
        !bare.starts_with("http://")
            && !bare.starts_with("https://")
            && !bare.starts_with("www.")
    });
    words.collect::<Vec<&str>>().join(" ")
}

fn tidy(text: &str) -> String {
    let lines = text.lines().filter(|line| !is_link_definition(line)).map(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        words.join(" ").trim_matches(['*', '_', '#', '>']).trim().to_string()
    });
    let mut cleaned = String::new();
    for line in lines {
        let blank = line.is_empty();
        if blank && (cleaned.is_empty() || cleaned.ends_with("\n\n")) {
            continue;
        }
        cleaned.push_str(&line);
        cleaned.push('\n');
        if blank {
            cleaned.push('\n');
        }
    }
    cleaned.replace("\n\n\n", "\n\n").trim().to_string()
}

fn is_junk_paragraph(paragraph: &str) -> bool {
    let lowered = paragraph.to_lowercase();
    let head = &lowered[..lowered.floor_char_boundary(JUDGED_HEAD_BYTES)];
    if JUNK_MARKERS.iter().any(|marker| head.contains(marker)) {
        return true;
    }
    if paragraph.len() < MIN_PARAGRAPH_BYTES && !paragraph.ends_with(['.', '!', '?', '…'])
    {
        return true;
    }
    let letters = paragraph.chars().filter(|character| character.is_alphabetic());
    let (shouted, total) = letters.fold((0, 0), |(shouted, total), character| {
        (shouted + usize::from(character.is_uppercase()), total + 1)
    });
    total > 0 && shouted as f32 > MAX_SHOUTED_SHARE * total as f32
}

fn readable_paragraphs(text: &str) -> Vec<&str> {
    let split: Vec<&str> = text
        .split("\n\n")
        .map(str::trim)
        .filter(|paragraph| !paragraph.is_empty())
        .collect();
    let readable: Vec<&str> =
        split.iter().copied().filter(|paragraph| !is_junk_paragraph(paragraph)).collect();
    let mut paragraphs = if readable.is_empty() { split } else { readable };
    let Some(&lead) = paragraphs.first() else {
        return paragraphs;
    };
    let overshadowed =
        paragraphs[1..].iter().any(|paragraph| paragraph.len() >= 2 * lead.len());
    if lead.len() < SHORT_LEAD_BYTES && overshadowed {
        paragraphs.remove(0);
    }
    paragraphs
}

fn without_wrapping_quotes(text: &str) -> &str {
    let opens = ['"', '\u{201c}', '\u{201e}'];
    let closes = ['"', '\u{201d}', '\u{201c}'];
    let Some(first) = text.chars().next().filter(|c| opens.contains(c)) else {
        return text;
    };
    let quotes = text.chars().filter(|c| opens.contains(c) || closes.contains(c)).count();
    let wrapped = quotes == 2 && text.ends_with(closes);
    if quotes.is_multiple_of(2) && !wrapped {
        return text;
    }
    let body = text[first.len_utf8()..].trim_start();
    match wrapped {
        true => body.trim_end_matches(closes).trim_end(),
        false => body,
    }
}

fn truncate(text: String) -> String {
    if text.len() <= DESCRIPTION_LIMIT {
        return text;
    }
    let end = text.floor_char_boundary(DESCRIPTION_LIMIT);
    let window = &text[..end];
    let stop = window.rfind(". ").map_or(end, |position| position + 1);
    format!("{}…", window[..stop].trim())
}

fn without_tail(text: String) -> String {
    let lowered = text.to_lowercase();
    let cut = TAIL_MARKERS.iter().filter_map(|marker| lowered.find(marker)).min();
    match cut {
        Some(cut) => text[..cut].trim_end().trim_end_matches(['-', ' ']).to_string(),
        None => text,
    }
}

fn without_lead_marker(paragraph: &str) -> &str {
    let bare = paragraph.trim_start_matches(['•', '·', '-', '*', ' ']);
    let digits = bare.trim_start_matches(|c: char| c.is_ascii_digit());
    let numbered = digits.len() < bare.len() && digits.starts_with(". ");
    if numbered { digits[2..].trim_start() } else { bare }
}

fn has_repeated_phrase(text: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut seen: HashMap<&[&str], usize> = HashMap::new();
    words.windows(REPEATED_PHRASE_WORDS).any(|phrase| {
        let count = seen.entry(phrase).or_default();
        *count += 1;
        *count >= MAX_PHRASE_REPEATS
    })
}

fn ends_cleanly(text: &str) -> String {
    let closers = ['.', '!', '?', '…', '"', ')', '»', '”', '“', '’', '。'];
    let unfinished = text.ends_with("...") || !text.ends_with(closers);
    let stop = [". ", "! ", "? "].iter().filter_map(|mark| text.rfind(mark)).max();
    match stop.filter(|&at| unfinished && at + 1 >= MIN_SENTENCE_KEPT_BYTES) {
        Some(at) => text[..=at].to_string(),
        None => text.to_string(),
    }
}

fn is_placeholder(text: &str) -> bool {
    let lowered = text.to_lowercase();
    text.len() < MIN_DESCRIPTION_BYTES
        || PLACEHOLDER_DESCRIPTIONS.iter().any(|marker| lowered.starts_with(marker))
}

pub fn description_score(text: &str, title: &str) -> Option<i64> {
    if text.split_whitespace().count() < MIN_DESCRIPTION_WORDS {
        return None;
    }
    let length = text.chars().count().min(DESCRIPTION_LIMIT) as i64;
    let separators = text.matches(" -- ").count() + text.matches(" ; ").count();
    let title_key = libraries::match_key(title);
    let mut score = length / 3;
    if !title_key.is_empty() && libraries::match_key(text).contains(&title_key) {
        score += TITLE_MENTION_POINTS;
    }
    if separators >= CONTENTS_SEPARATORS {
        score -= CONTENTS_PENALTY;
    }
    if length >= UNFINISHED_BYTES && !text.ends_with(['.', '!', '?', '…', '"', '»', '。'])
    {
        score -= UNFINISHED_PENALTY;
    }
    Some(score)
}

pub fn clean_description(text: &str) -> String {
    let text = libraries::unmojibaked(text);
    let garbage = |c: char| c == '\u{fffd}' || ('\u{80}'..='\u{9f}').contains(&c);
    let text: String = text.chars().filter(|&c| !garbage(c)).collect();
    let cut = text.find("----------").unwrap_or(text.len());
    let mut text = text[..cut].trim().replace('\r', "");
    for (entity, character) in ENTITIES {
        text = text.replace(entity, character);
    }
    for emphasis in ["**", "__"] {
        text = text.replace(emphasis, "");
    }
    let stripped = without_citations(&without_links(&without_tags(&text)));
    let text = tidy(&without_urls(&stripped));
    let scripts = [
        is_mostly_latin,
        is_mostly_hangul,
        is_mostly_japanese,
        is_mostly_cyrillic,
        is_mostly_telugu,
        is_mostly_devanagari,
        is_mostly_greek,
        is_mostly_arabic,
        is_mostly_hebrew,
    ];
    let readable = scripts.iter().any(|script| script(&text));
    if is_subject_list(&text) || !readable {
        return String::new();
    }
    let paragraphs = readable_paragraphs(&text);

    let mut kept = String::new();
    for paragraph in paragraphs {
        let extra = paragraph.len() + "\n\n".len();
        if !kept.is_empty() && kept.len() + extra > DESCRIPTION_TARGET {
            break;
        }
        if !kept.is_empty() {
            kept.push_str("\n\n");
        }
        kept.push_str(paragraph);
    }
    let kept = without_tail(truncate(kept));
    let kept = without_wrapping_quotes(&kept);
    let kept = ends_cleanly(without_lead_marker(kept));
    if is_reader_comment(&kept) || is_placeholder(&kept) || has_repeated_phrase(&kept) {
        return String::new();
    }
    kept
}

fn without_quotations(text: &str) -> String {
    let mut quoted = false;
    let mut kept = String::with_capacity(text.len());
    for character in text.chars() {
        if QUOTE_MARKS.contains(&character) {
            quoted = !quoted;
            continue;
        }
        if !quoted {
            kept.push(character);
        }
    }
    kept
}

fn spoken_words(text: &str) -> String {
    let lowered = without_quotations(text).to_lowercase();
    let words = lowered
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty());
    format!(" {} ", words.collect::<Vec<&str>>().join(" "))
}

fn is_reader_comment(text: &str) -> bool {
    let Some(first) = text.chars().next() else {
        return false;
    };
    let words = spoken_words(text);
    let has = |phrases: &[&str]| phrases.iter().any(|phrase| words.contains(phrase));
    let opens = |phrases: &[&str]| phrases.iter().any(|phrase| words.starts_with(phrase));
    let lowercase_i = without_quotations(text).contains(" i ");
    let noise = ["!!", "??", "...."].iter().any(|mark| text.contains(mark));
    let verdict_points = if text.len() < SHORT_COMMENT_BYTES { 2 } else { 1 };
    let points = [
        (first.is_lowercase(), 2),
        (has(READER_VERDICTS), verdict_points),
        (lowercase_i, 2),
        (opens(READER_OPENINGS), 1),
        (noise || has(&[" u ", " ur ", " lol ", " lmao ", " idk "]), 1),
        (text.len() < TERSE_COMMENT_BYTES, 1),
    ];
    let total: u8 =
        points.iter().filter(|(earned, _)| *earned).map(|(_, points)| points).sum();
    total >= 2
}

fn stop_word_languages(word: &str) -> u64 {
    let languages = |word: &str| STOP_WORD_LANGUAGES.get(word).copied().unwrap_or(0);
    if word.len() > MAX_STOP_WORD_BYTES {
        return 0;
    }
    if !word.is_ascii() {
        return languages(&word.to_lowercase());
    }
    let mut lowered = [0u8; MAX_STOP_WORD_BYTES];
    let bytes = &mut lowered[..word.len()];
    bytes.copy_from_slice(word.as_bytes());
    bytes.make_ascii_lowercase();
    languages(str::from_utf8(bytes).expect("ascii stays utf-8"))
}

fn stop_word_hits(text: &str) -> ([usize; SOURCE_LANGUAGES.len()], usize) {
    let words = text
        .split(|character: char| !character.is_alphabetic())
        .filter(|word| !word.is_empty());
    let mut hits = [0usize; SOURCE_LANGUAGES.len()];
    let mut count = 0;
    for word in words {
        count += 1;
        let languages = stop_word_languages(word);
        for (language, hit) in hits.iter_mut().enumerate() {
            *hit += (languages >> language & 1) as usize;
        }
    }
    (hits, count)
}

fn is_kindred(left: usize, right: usize) -> bool {
    let pair = (SOURCE_LANGUAGES[left], SOURCE_LANGUAGES[right]);
    KINDRED_LANGUAGES.contains(&pair) || KINDRED_LANGUAGES.contains(&(pair.1, pair.0))
}

/// Whether a title has function words of other languages only. Words the language of the
/// catalogue uses too (`es` in German, `over` in English) prove nothing.
pub fn is_foreign_title(title: &str, language: usize) -> bool {
    let code = SOURCE_LANGUAGES[language];
    let shared = SHARED_WORDS.iter().find(|(known, _)| *known == code);
    let is_shared = |word: &str| {
        let word = word.to_lowercase();
        shared.is_some_and(|(_, words)| words.split(' ').any(|known| known == word))
    };
    let words: Vec<&str> = title
        .split(|character: char| !character.is_alphabetic())
        .filter(|word| !word.is_empty())
        .collect();
    let is_foreign = |word: &&str| {
        let languages = stop_word_languages(word);
        let mut others =
            (0..SOURCE_LANGUAGES.len()).filter(|&at| languages >> at & 1 == 1);
        others.any(|other| !is_kindred(other, language)) && !is_shared(word)
    };
    let is_own = |word: &&str| stop_word_languages(word) >> language & 1 == 1;
    words.len() >= FOREIGN_TITLE_WORDS
        && !words.iter().any(is_own)
        && words.iter().any(is_foreign)
}

/// A Wikidata label in the catalogue's language for a title that is still English
/// (`The Hobbit` → `Le Hobbit`) or, where the language has a script of its own, still
/// in another script (`ha-Aḥim Ḳaramazov` → `האחים קרמזוב`), without a trailing `(…)`.
pub fn localized_title(title: &str, label: &str, language: usize) -> Option<String> {
    let english = crate::language_index("en");
    let disambiguated = label.ends_with(')').then(|| label.rsplit_once(" (")).flatten();
    let label = disambiguated.map_or(label, |(head, _)| head).trim();
    let translated = language != english
        && detect_language(title) == Some(english)
        && detect_language(label) != Some(english);
    let written = lacks_own_script(title, language) && !lacks_own_script(label, language);
    let same = title_key(label, &[]) == title_key(title, &[]);
    (!label.is_empty() && (translated || written) && !same).then(|| label.to_string())
}

pub fn detect_language(text: &str) -> Option<usize> {
    if is_mostly_hangul(text) {
        return Some(crate::language_index("ko"));
    }
    if text.chars().any(is_kana) {
        return Some(crate::language_index("ja"));
    }
    if is_mostly_cyrillic(text) {
        return cyrillic_language(text);
    }
    let scripts: [(Script, &str); 5] = [
        (is_mostly_telugu, "te"),
        (is_mostly_devanagari, "hi"),
        (is_mostly_greek, "el"),
        (is_arabic_language, "ar"),
        (is_mostly_hebrew, "he"),
    ];
    if let Some((_, code)) = scripts.iter().find(|(script, _)| script(text)) {
        return Some(crate::language_index(code));
    }
    let (hits, words) = stop_word_hits(text);
    let best = (0..hits.len()).max_by_key(|&language| hits[language])?;
    let others = hits.iter().enumerate().filter(|&(language, _)| language != best);
    let runner_up = others.map(|(_, &count)| count).max().unwrap_or(0);
    let thin =
        words >= JUDGED_WORDS && (hits[best] as f32) < MIN_STOP_WORD_SHARE * words as f32;
    (hits[best] > runner_up && !thin).then_some(best)
}

fn is_mostly(text: &str, script: impl Fn(char) -> bool) -> bool {
    let letters = text.chars().filter(|character| character.is_alphabetic());
    let (matching, total) = letters.fold((0, 0), |(matching, total), character| {
        (matching + usize::from(script(character)), total + 1)
    });
    total == 0 || matching * 2 > total
}

pub fn is_mostly_latin(text: &str) -> bool {
    is_mostly(text, |character| (character as u32) < 0x250)
}

pub fn is_mostly_hangul(text: &str) -> bool {
    text.chars().any(char::is_alphabetic)
        && is_mostly(text, |character| HANGUL.contains(&character))
}

pub fn is_mostly_cyrillic(text: &str) -> bool {
    text.chars().any(char::is_alphabetic) && is_mostly(text, is_cyrillic)
}

fn is_bulgarian(lowered: &str) -> bool {
    let voiced = |rest: &str| {
        rest.starts_with(|next: char| next.is_alphabetic() && !SOFT_VOWELS.contains(next))
    };
    let (hits, _) = stop_word_hits(lowered);
    let (bulgarian, russian) = (crate::language_index("bg"), crate::language_index("ru"));
    lowered.split('ъ').skip(1).any(voiced) || hits[bulgarian] > hits[russian]
}

/// The language of a Cyrillic text: its own letters decide (Serbian `ј љ њ`, Ukrainian
/// `і ї є ґ`, Russian `ы э ё`), then Bulgarian `ъ` as a vowel or stop words, else
/// Russian. Macedonian and Belarusian have no catalogue.
pub fn cyrillic_language(text: &str) -> Option<usize> {
    let lowered = text.to_lowercase();
    let shown = |letters: &str| lowered.contains(|letter| letters.contains(letter));
    let lettered = CYRILLIC_LETTERS.iter().find(|(letters, _)| shown(letters));
    let code = match lettered {
        Some(&(_, code)) => code?,
        None if is_bulgarian(&lowered) => "bg",
        None => "ru",
    };
    Some(crate::language_index(code))
}

pub fn is_mostly_greek(text: &str) -> bool {
    text.chars().any(char::is_alphabetic) && is_mostly(text, is_greek)
}

/// Arabic script without the letters only Persian, Urdu, Pashto and Kurdish use.
fn is_arabic_language(text: &str) -> bool {
    is_mostly_arabic(text)
        && !text.contains(|letter| OTHER_ARABIC_SCRIPT_LETTERS.contains(letter))
}

pub fn is_mostly_arabic(text: &str) -> bool {
    text.chars().any(char::is_alphabetic) && is_mostly(text, is_arabic)
}

pub fn is_mostly_hebrew(text: &str) -> bool {
    text.chars().any(char::is_alphabetic) && is_mostly(text, is_hebrew)
}

/// Modern Greek as a publisher prints it: every longer word carries an accent, which
/// machine-made original-script fields lack.
pub fn is_accented_greek(text: &str) -> bool {
    let letters = text.chars().filter(|letter| letter.is_alphabetic()).count();
    let accented = text.nfd().any(|mark| ('\u{300}'..='\u{36f}').contains(&mark));
    let misplaced = text.nfc().any(|mark| ('\u{300}'..='\u{36f}').contains(&mark));
    let shouted = !text.chars().any(char::is_lowercase);
    let marked = accented || shouted || letters <= GREEK_UNACCENTED_LETTERS;
    is_mostly_greek(text) && marked && !misplaced
}

pub fn is_mostly_telugu(text: &str) -> bool {
    text.chars().any(char::is_alphabetic) && is_mostly(text, is_telugu)
}

pub fn is_mostly_devanagari(text: &str) -> bool {
    text.chars().any(char::is_alphabetic) && is_mostly(text, is_devanagari)
}

pub fn is_mostly_chinese(text: &str) -> bool {
    is_mostly_japanese(text) && !text.chars().any(is_kana)
}

pub fn is_mostly_japanese(text: &str) -> bool {
    text.chars().any(char::is_alphabetic) && is_mostly(text, is_cjk)
}

pub fn udc_language(udc: &str) -> Option<&'static str> {
    let longest = UDC_LANGUAGES
        .iter()
        .filter(|(prefix, _)| udc.starts_with(prefix))
        .max_by_key(|(prefix, _)| prefix.len());
    longest.map(|&(_, language)| language)
}

pub fn is_romanised_korean(text: &str) -> bool {
    text.contains(['ŭ', 'ŏ', 'Ŭ', 'Ŏ', 'ʻ'])
}

pub fn has_own_script(language: usize) -> bool {
    OWN_SCRIPTS.iter().any(|(code, _)| *code == LANGUAGES[language])
}

pub fn is_own_script(text: &str, language: usize) -> bool {
    let own = OWN_SCRIPTS.iter().find(|(code, _)| *code == LANGUAGES[language]);
    own.is_some_and(|(_, script)| script(text))
}

/// Whether `text` lacks the script of a language that has one; Serbian takes Latin too.
fn lacks_own_script(text: &str, language: usize) -> bool {
    has_own_script(language)
        && LANGUAGES[language] != "sr"
        && !is_own_script(text, language)
}

pub fn is_native_script(text: &str, language: usize) -> bool {
    is_own_script(text, language) || is_mostly_latin(text)
}

fn without_article(tokens: &[String]) -> String {
    let skip = matches!(tokens.first().map(String::as_str), Some("the" | "a" | "an"));
    tokens[usize::from(skip)..].join(" ")
}

fn possessive_length(tokens: &[String], author_name: &str) -> Option<usize> {
    let name = tokenize(author_name);
    let possessive = format!("{}s", name.last()?);
    let position = tokens.iter().take(4).position(|token| *token == possessive)?;
    tokens[..position].iter().all(|token| name.contains(token)).then_some(position + 1)
}

pub fn title_key(title: &str, author_names: &[&str]) -> String {
    let main = title.split([':', ';', '(', '/']).next().unwrap_or(title);
    let mut tokens = tokenize(main);
    let possessive =
        author_names.iter().find_map(|name| possessive_length(&tokens, name));
    if let Some(length) = possessive.filter(|&length| length < tokens.len()) {
        tokens.drain(..length);
    }
    without_article(&tokens)
}

pub fn series_key(name: &str) -> String {
    without_article(&tokenize(name))
}

struct Vote<'a> {
    key: String,
    count: usize,
    spelling: &'a str,
    position: u16,
}

/// Key, spelling and volume number of a title or series name.
type Ballot<'a> = (String, &'a str, u16);

/// The most common name. Reprints often drop its article, so a share of them keeps it.
fn tally(mut ballots: Vec<Ballot>) -> Option<Vote> {
    ballots.sort_unstable();
    let groups = ballots.chunk_by(|a, b| a.0 == b.0);
    let best = groups.max_by(|a, b| a.len().cmp(&b.len()).then(b[0].0.cmp(&a[0].0)))?;
    let has_article =
        |ballot: &Ballot| series_key(ballot.1) != tokenize(ballot.1).join(" ");
    let articles = best.iter().filter(|ballot| has_article(ballot)).count();
    let wants_article = articles * ARTICLE_SHARE >= best.len();
    let spellings = best.chunk_by(|a, b| a.1 == b.1);
    let spelling = spellings
        .max_by_key(|same| {
            let is_complete = has_article(&same[0]) == wants_article;
            (!is_shouted(same[0].1), is_complete, same.len())
        })
        .map_or("", |same| same[0].1);
    let mut positions: Vec<u16> =
        best.iter().map(|ballot| ballot.2).filter(|&position| position > 0).collect();
    positions.sort_unstable();
    let position = positions.chunk_by(|a, b| a == b).max_by_key(|same| same.len());
    Some(Vote {
        key: best[0].0.clone(),
        count: best.len(),
        spelling,
        position: position.map_or(0, |same| same[0]),
    })
}

fn is_series_label(title: &str, series: &str) -> bool {
    let label = tokenize(title);
    let named: Vec<&String> = label
        .iter()
        .take_while(|token| !token.bytes().all(|byte| byte.is_ascii_digit()))
        .collect();
    let series = tokenize(series);
    !named.is_empty()
        && series.len() > named.len()
        && named.iter().zip(&series).all(|(label, name)| *label == name)
}

fn without_volume_prefix(title: &str, series: &str) -> Option<(String, u16)> {
    let labels = std::iter::once(series).chain(VOLUME_LABELS);
    labels.filter(|label| !label.is_empty()).find_map(|label| {
        let number = title.get(label.len()..)?.trim_start_matches([' ', '.', ',']);
        let after = number.trim_start_matches(|digit: char| digit.is_ascii_digit());
        let volume = number[..number.len() - after.len()].parse().ok()?;
        let separated = after.trim_start().starts_with(['.', ':', '-', '–']);
        let stripped = libraries::without_series(title, label);
        let worded = stripped.starts_with(char::is_alphanumeric);
        (separated && worded && stripped != title).then_some((stripped, volume))
    })
}

fn named_volume(title: &str, names: &[String]) -> Option<(String, String, u16)> {
    names.iter().find_map(|name| {
        let (title, volume) = without_volume_prefix(title, name)?;
        Some((title, name.clone(), volume))
    })
}

fn adopt_series(entries: &mut [Entry], writers: &[String]) {
    let mut known: HashMap<&str, Vec<String>> = HashMap::new();
    for (entry, writer) in entries.iter().zip(writers) {
        let names = known.entry(writer).or_default();
        if !entry.series.is_empty() && !names.contains(&entry.series) {
            names.push(entry.series.clone());
        }
    }
    for (entry, writer) in entries.iter_mut().zip(writers) {
        let names = known.get(writer.as_str()).filter(|_| entry.series.is_empty());
        let found = names.and_then(|names| named_volume(&entry.title, names));
        let Some((title, series, volume)) = found.filter(|_| !writer.is_empty()) else {
            continue;
        };
        if entry.alternate.is_empty() {
            entry.alternate = std::mem::take(&mut entry.title);
        }
        (entry.title, entry.series, entry.series_position) = (title, series, volume);
    }
}

fn is_volume_number(label: &str) -> bool {
    let Some((marker, number)) = label.rsplit_once(' ') else {
        return false;
    };
    let marker = marker.to_lowercase();
    let numeric = !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit());
    numeric && VOLUME_WORDS.contains(&marker.rsplit(' ').next().unwrap_or_default())
}

fn is_noise(inner: &str) -> bool {
    let lowered = inner.trim().to_lowercase();
    let numbered = lowered.rsplit_once('#').is_some_and(|(name, number)| {
        !name.trim().is_empty() && number.parse::<u16>().is_ok()
    });
    let counted = lowered.contains(' ') && is_volume_number(&lowered);
    let is_edition = |word: &str| {
        EDITION_WORDS.contains(&word)
            || EDITION_ENDINGS.iter().any(|ending| word.ends_with(ending))
    };
    lowered.split(' ').any(is_edition)
        || lowered.ends_with(" text")
        || NOISE_WORDS.contains(&lowered.as_str())
        || numbered
        || counted
}

fn without_noise(title: &str) -> String {
    let mut kept = String::with_capacity(title.len());
    let mut rest = title;
    while let Some(start) = rest.find(['(', '[']) {
        let closer = if rest[start..].starts_with('(') { ')' } else { ']' };
        let end = rest[start..].find(closer).map(|end| start + end);
        kept.push_str(&rest[..start]);
        let Some(end) = end else {
            rest = &rest[start + 1..];
            continue;
        };
        if !is_noise(&rest[start + 1..end]) {
            kept.push_str(&rest[start..=end]);
        }
        rest = &rest[end + 1..];
    }
    kept + rest
}

/// `Soil and Water, Third Edition` → `Soil and Water`.
fn without_edition_tail(title: &str) -> &str {
    let (head, last) = title.rsplit_once(' ').unwrap_or_default();
    let last = last.trim_end_matches('.').to_lowercase();
    if !["edition", "ed", "edn"].contains(&last.as_str()) {
        return title;
    }
    let is_count = |word: &str| {
        let ordinal =
            ["st", "nd", "rd", "th"].iter().find_map(|end| word.strip_suffix(end));
        ordinal.is_some_and(|number| number.parse::<u16>().is_ok())
            || EDITION_COUNTS.contains(&word)
    };
    let mut head = head;
    let mut counted = false;
    while let Some((rest, word)) = head.rsplit_once(' ') {
        let word = word.to_lowercase();
        if !is_count(&word) && !EDITION_REMARKS.contains(&word.as_str()) {
            break;
        }
        counted |= is_count(&word);
        head = rest;
    }
    let name = head.trim_end_matches([' ', ',', ':', ';', '-', '–', '.']);
    let before = name.rsplit(' ').next().unwrap_or_default().to_lowercase();
    let is_phrase =
        ENGLISH_SMALL_WORDS.contains(&before.as_str()) || before.ends_with("'s");
    let is_apart = name.len() < head.len() && last == "edition";
    let is_remark = is_apart || counted && !is_phrase;
    if is_remark && name.contains(char::is_alphabetic) { name } else { title }
}

/// `[Letters from the coast]` → `Letters from the coast`.
fn without_outer_brackets(title: &str) -> &str {
    let inner = title.strip_prefix('[').and_then(|title| title.strip_suffix(']'));
    inner.filter(|inner| !inner.contains(['[', ']'])).unwrap_or(title)
}

fn without_volume_tail(title: &str) -> &str {
    let numbered = title.rsplit_once(" #");
    let numbered = numbered.filter(|(_, number)| number.parse::<u16>().is_ok());
    if let Some((head, _)) = numbered {
        return head;
    }
    match title.rsplit_once(", ") {
        Some((head, tail)) if is_volume_number(&tail.to_lowercase()) => head,
        _ => title,
    }
}

fn without_responsibility(title: &str) -> &str {
    let outside = |(at, _): &(usize, &str)| {
        let before = &title[..*at];
        before.matches(['(', '[']).count() == before.matches([')', ']']).count()
    };
    let responsibility = |(at, _): &(usize, &str)| {
        let tail = &title[at + 3..];
        tail.contains(';') || tail.starts_with(char::is_lowercase)
    };
    let mut slashes = title.match_indices(" / ").filter(outside);
    let cut = slashes.find(responsibility);
    let head = cut.map_or(title, |(at, _)| &title[..at]);
    if head.is_empty() { title } else { head }
}

fn without_series_prefix<'a>(title: &'a str, series: &str) -> &'a str {
    let head = title.get(..series.len()).unwrap_or_default();
    if series.is_empty() || head.to_lowercase() != series.to_lowercase() {
        return title;
    }
    let rest = &title[head.len()..];
    let remainder = [" - ", " – ", ": ", ". "]
        .iter()
        .find_map(|separator| rest.strip_prefix(separator))
        .unwrap_or_default();
    let first = remainder.split(' ').next().unwrap_or_default().to_lowercase();
    let labelled =
        VOLUME_WORDS.contains(&first.as_str()) || remainder.starts_with(char::is_numeric);
    if remainder.is_empty() || labelled { title } else { remainder }
}

fn without_series_tail<'a>(title: &'a str, series: &str) -> &'a str {
    let bracketed = title.strip_suffix(')').and_then(|head| head.rsplit_once(" ("));
    match bracketed {
        Some((head, inner))
            if !series.is_empty() && series_key(inner) == series_key(series) =>
        {
            head
        }
        _ => title,
    }
}

fn tail_series(title: &str) -> Option<(String, u16)> {
    let bracketed = title.strip_suffix(')').and_then(|head| head.rsplit_once(" ("));
    let inner = bracketed.map_or(title, |(_, inner)| inner);
    let (name, number) = match inner.rsplit_once(" #") {
        Some(numbered) => numbered,
        None if is_volume_number(&inner.to_lowercase()) => {
            let (labelled, number) = inner.rsplit_once(' ')?;
            (labelled.rsplit_once(' ')?.0, number)
        }
        None => return None,
    };
    let number: u16 = number
        .parse()
        .ok()
        .filter(|&number| (1..=MAX_SERIES_MEMBERS as u16).contains(&number))?;
    let name = name.trim_end_matches(',').trim();
    (name.len() >= 4).then(|| (name.to_string(), number))
}

fn listed_series(alternate: &str, title: &str) -> Option<(String, u16)> {
    let listed = alternate.rsplit(';').next()?.trim();
    let (name, rest) = listed.split_once(". ")?;
    let (name, number) = name.rsplit_once(' ')?;
    let number: u16 = number
        .parse()
        .ok()
        .filter(|&number| (1..=MAX_SERIES_MEMBERS as u16).contains(&number))?;
    let named = name.trim().len() >= 4 && title_key(rest, &[]) == title_key(title, &[]);
    named.then(|| (name.trim().to_string(), number))
}

fn tidy_title(title: &str) -> String {
    let mut title = without_accession_number(&libraries::sanitized(title));
    for tag in EDITION_TAGS {
        if let Some(start) = title.to_ascii_lowercase().find(tag) {
            title.replace_range(start..start + tag.len(), "");
        }
    }
    let title = without_outer_brackets(title.trim());
    let title = without_noise(without_responsibility(title));
    let title = match title.rsplit_once(" - ") {
        Some((head, tail)) if tail.to_lowercase().ends_with("edition") => {
            head.to_string()
        }
        _ => title,
    };
    let title = without_edition_tail(without_volume_tail(title.trim()));
    let title = title.trim_end_matches([' ', ';', '/', ':', '=', ',', '-', '–']);
    let title = title.trim();
    let title = match title.rsplit_once(". ") {
        Some((head, tail)) if libraries::is_genre(tail.trim_end_matches('.')) => head,
        _ => title,
    };
    let last = title.rsplit(' ').next().unwrap_or_default();
    let word = last.strip_suffix('.').unwrap_or_default();
    let abbreviated = ABBREVIATIONS.contains(&word.to_lowercase().as_str());
    let worded = word.chars().count() > 2 && word.chars().any(char::is_lowercase);
    let dotted = worded && !abbreviated && word.chars().all(char::is_alphabetic);
    title.strip_suffix('.').filter(|_| dotted).unwrap_or(title).to_string()
}

/// `Marcher Sur Elle` → `Marcher sur elle`, for titles with every word capitalized.
fn with_small_words(title: &str, code: &str) -> String {
    let small = SMALL_WORDS.iter().find(|(known, _)| *known == code);
    let is_capitalized = |word: &str| {
        let shouted = word.chars().filter(|letter| letter.is_uppercase()).count();
        !word.starts_with(char::is_lowercase) && shouted < SHOUTED_LETTERS
    };
    let words: Vec<&str> = title.split(' ').collect();
    let Some((_, small)) =
        small.filter(|_| words.iter().all(|word| is_capitalized(word)))
    else {
        return title.to_string();
    };
    let mut starts = true;
    let written = words.into_iter().map(|word| {
        let lowered = word.to_lowercase();
        let is_small = !starts && small.split_whitespace().any(|known| known == lowered);
        starts = word.ends_with([':', '.', '!', '?', '-', '–', '/', ';']);
        if is_small { lowered } else { word.to_string() }
    });
    written.collect::<Vec<_>>().join(" ")
}

fn is_shouted(title: &str) -> bool {
    let mut letters = title.chars().filter(|character| character.is_alphabetic());
    title.split_whitespace().count() >= 2 && letters.all(char::is_uppercase)
}

fn is_roman_number(word: &str) -> bool {
    word.len() > 1 && word.chars().all(|letter| "IVXLC".contains(letter))
}

fn capitalized(word: &str) -> String {
    let mut letters = word.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

/// A shouted title in the case its language writes titles in. English and German ones get
/// capitals on all but small words, as nouns cannot be told there.
fn recased(title: &str, code: &str) -> String {
    let language = SOURCE_LANGUAGES.iter().position(|&known| known == code);
    let has_capitals = ["en", "de"].contains(&code);
    let is_small = |word: &str| match code {
        "en" => ENGLISH_SMALL_WORDS.contains(&word),
        _ => language.is_some_and(|at| stop_word_languages(word) >> at & 1 == 1),
    };
    let mut starts = true;
    let words = title.split(' ').map(|word| {
        let lowered = word.to_lowercase();
        let is_first =
            std::mem::replace(&mut starts, word.ends_with([':', '.', '!', '?', '-']));
        if is_roman_number(word) {
            return word.to_string();
        }
        match is_first || has_capitals && !is_small(&lowered) {
            true => capitalized(&lowered),
            false => lowered,
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

/// `art de la guerre` → `Art de la guerre`; `iPhone` and `ha-Derekh` stay.
fn with_first_capital(title: &str, code: &str) -> String {
    let first = title.split(' ').next().unwrap_or_default();
    let is_plain = first.chars().skip(1).all(char::is_lowercase);
    let is_word = first.chars().nth(1).is_some() && is_plain;
    let has_case = !["he", "ar", "ja", "ko", "zh"].contains(&code);
    if is_word && has_case { capitalized(title) } else { title.to_string() }
}

/// Numbers the volumes of a series that all have its name as their title.
pub fn number_volumes(entries: &mut [Entry], books: &[Book]) {
    let key = |entry: &Entry| {
        (title_key(&entry.title, &[]), books[entry.book].authors.first().copied())
    };
    let mut volumes: HashMap<_, Vec<u16>> = HashMap::new();
    for entry in entries.iter() {
        volumes.entry(key(entry)).or_default().push(entry.series_position);
    }
    for entry in entries {
        let positions = &volumes[&key(entry)];
        if positions.len() > 1 && positions.iter().all(|&position| position > 0) {
            entry.title = format!("{} {}", entry.title, entry.series_position);
        }
    }
}

fn without_accession_number(title: &str) -> String {
    let Some((number, rest)) = title.split_once(' ') else {
        return title.to_string();
    };
    let numbered = number.len() == 5 && number.bytes().all(|byte| byte.is_ascii_digit());
    let mut letters = rest.chars();
    match letters.next() {
        Some(first) if numbered && first.is_lowercase() => {
            first.to_uppercase().chain(letters).collect()
        }
        _ => title.to_string(),
    }
}

fn award(earned: bool, points: i32) -> i32 {
    if earned { points } else { 0 }
}

fn banded<T: PartialOrd>(value: T, points: &[(T, i32)]) -> i32 {
    points.iter().find(|(start, _)| value >= *start).map_or(0, |(_, points)| *points)
}

type RankedCover = (i32, u16, u32);

fn curated_points(book: &Book, cover: u32, edition_year: u16) -> i32 {
    let year = if edition_year > 0 { edition_year } else { book.year };
    if year < MODERN_EDITION {
        return 0;
    }
    match book.covers.iter().position(|&curated| curated == cover) {
        Some(0) => COVER_CURATED_POINTS,
        Some(_) => COVER_LISTED_POINTS,
        None => 0,
    }
}

#[derive(Default)]
pub struct Entry {
    pub book: usize,
    pub title: String,
    pub cover: u32,
    pub alternate: String,
    pub series: String,
    pub series_position: u16,
    pub score: f32,
    pub sticky: Option<u8>,
    /// The pack of a published work that gave up its place, where it returns if it fits.
    pub displaced: Option<u8>,
    local_title: bool,
}

struct Resolver<'a> {
    titles: &'a Titles,
    language: usize,
}

impl<'a> Resolver<'a> {
    fn title(&self, record: &TitleRecord) -> &'a str {
        self.titles.title(record)
    }

    fn is_local(&self, record: &TitleRecord) -> bool {
        record.language as usize == self.language
            && !is_foreign_title(self.title(record), self.language)
    }

    fn spelling(&self, record: &TitleRecord, series: &str) -> &'a str {
        let title = self.title(record);
        let subtitle = self.titles.subtitle(record);
        let named = subtitle.chars().next().is_some_and(char::is_uppercase);
        if !named || !is_series_label(title, series) {
            return title;
        }
        subtitle
    }

    fn unshouted(&self, title: String, records: &[&TitleRecord], code: &str) -> String {
        if !is_shouted(&title) {
            return title;
        }
        let key = title_key(&title, &[]);
        let cased = records
            .iter()
            .map(|record| tidy_title(self.title(record)))
            .find(|spelling| !is_shouted(spelling) && title_key(spelling, &[]) == key);
        match cased {
            Some(spelling) => spelling,
            None => recased(&title, code),
        }
    }

    fn choose_title(
        &self,
        work_title: &str,
        series: &str,
        records: &[&TitleRecord],
    ) -> (String, String) {
        let mut ballots: Vec<(String, &str, u16)> = records
            .iter()
            .map(|record| self.spelling(record, series))
            .filter(|title| is_native_script(title, self.language))
            .filter(|title| {
                LANGUAGES[self.language] != "ko" || !is_romanised_korean(title)
            })
            .map(|title| (title_key(title, &[]), title, 0))
            .filter(|ballot| !ballot.0.is_empty())
            .collect();
        let native =
            |ballot: &(String, &str, u16)| is_own_script(ballot.1, self.language);
        if ballots.iter().any(native) {
            ballots.retain(native);
        }
        let own_key = title_key(work_title, &[]);
        let own = ballots.iter().filter(|ballot| ballot.0 == own_key).count();
        let keep = (work_title.to_string(), String::new());
        let Some(best) = tally(ballots) else {
            return keep;
        };
        let retitle = (best.spelling.to_string(), work_title.to_string());
        if best.key == own_key {
            return keep;
        }
        let foreign = |title: &str| {
            is_foreign_title(title, self.language)
                || lacks_own_script(title, self.language)
        };
        if foreign(best.spelling) && !work_title.is_empty() && !foreign(work_title) {
            return keep;
        }
        if own == 0 || own_key.is_empty() || !is_native_script(work_title, self.language)
        {
            return retitle;
        }
        let common = best.count >= 2 && best.count > own * 2;
        if own_key.contains(&best.key) {
            return if common { retitle } else { keep };
        }
        if best.key.contains(&own_key) {
            return keep;
        }
        match (common, best.count >= 2) {
            (true, _) => retitle,
            (false, true) => (work_title.to_string(), best.spelling.to_string()),
            _ => keep,
        }
    }

    fn choose_series(&self, records: &[&TitleRecord]) -> (String, u16) {
        let ballots = records
            .iter()
            .map(|record| (self.titles.series(record), record.position))
            .filter(|(name, _)| !name.is_empty())
            .map(|(name, position)| (series_key(name), name, position))
            .collect();
        tally(ballots)
            .map_or((String::new(), 0), |vote| (vote.spelling.to_string(), vote.position))
    }

    fn cover_score(&self, record: &TitleRecord, title: &str, book: &Book) -> i32 {
        let matching = title_key(self.title(record), &[]) == title;
        banded(record.readers, &COVER_READER_POINTS)
            + award(matching, COVER_TITLE_POINTS)
            + banded(record.year, &COVER_EDITION_POINTS)
            + banded(self.titles.publisher_editions(record), &COVER_REACH_POINTS)
            + curated_points(book, record.cover, record.year)
            - award(record.special, COVER_SPECIAL_PENALTY)
            - award(record.scanned, COVER_SCAN_PENALTY)
    }

    fn best_cover(
        &self,
        records: &[&TitleRecord],
        title: &str,
        language: usize,
        book: &Book,
    ) -> Option<RankedCover> {
        let usable = records
            .iter()
            .filter(|record| record.cover > 0)
            .filter(|record| record.language as usize == language)
            .filter(|record| is_native_script(self.title(record), language))
            .filter(|record| !is_foreign_title(self.title(record), language));
        usable
            .map(|record| {
                (self.cover_score(record, title, book), record.year, record.cover)
            })
            .max()
    }

    fn unclaimed_cover(
        &self,
        records: &[&TitleRecord],
        book: &Book,
    ) -> Option<RankedCover> {
        let usable = book.covers.iter().filter(|&&cover| {
            let held = records.iter().any(|record| record.cover == cover);
            cover > 0 && !held && !self.titles.is_claimed_cover(cover)
        });
        usable.map(|&cover| (curated_points(book, cover, 0), 0, cover)).max()
    }

    fn resolve(&self, index: usize, book: &Book) -> Entry {
        let records: Vec<&TitleRecord> = self
            .titles
            .of(book.work)
            .iter()
            .filter(|record| !is_bad_title(self.title(record)))
            .collect();
        let local: Vec<&TitleRecord> =
            records.iter().copied().filter(|record| self.is_local(record)).collect();
        let (series, series_position) = self.choose_series(&local);
        let (franchise, franchise_position) = self.choose_series(&records);
        let voters = if local.is_empty() { &records } else { &local };
        let (mut title, mut alternate) = self.choose_title(&book.title, "", voters);
        if is_series_label(&title, &franchise) {
            (title, alternate) = self.choose_title(&book.title, &franchise, voters);
        }
        let stripped = without_volume_prefix(&title, &series);
        let title = stripped.map_or(title, |(title, _)| title);
        let title = without_series_prefix(&title, &series).to_string();
        let raw = libraries::sanitized(&title);
        let tail = tail_series(&raw);
        let tidied = tidy_title(&title);
        let bare =
            |(name, _): &(String, u16)| title_key(name, &[]) == title_key(&tidied, &[]);
        let title = if tail.as_ref().is_some_and(bare) && !raw.ends_with(')') {
            raw
        } else {
            tidied
        };
        alternate = tidy_title(&alternate);
        let mut series = series;
        let mut series_position = series_position;
        if let Some(found) = tail.filter(|_| series.is_empty()) {
            (series, series_position) = found;
        }
        if series.is_empty() {
            let listed = listed_series(&alternate, &title);
            if let Some((name, position)) = listed {
                (series, series_position) = (name, position);
                alternate.clear();
            }
        }
        let words = |text: &str| format!(" {text} ");
        let named =
            words(&title_key(&title, &[])).contains(&words(&series_key(&franchise)));
        if series.is_empty() && !franchise.is_empty() && named {
            (series, series_position) = (franchise, franchise_position);
        }
        let mut title = without_series_tail(&title, &series).to_string();
        let bare = |candidate: &str| series_key(candidate) == series_key(&series);
        if !series.is_empty() && bare(&title) {
            let serial = |record: &&&TitleRecord| bare(self.titles.series(record));
            let titles =
                voters.iter().filter(serial).map(|record| tidy_title(self.title(record)));
            let named =
                titles.filter(|candidate| !candidate.is_empty() && !bare(candidate));
            if let Some(named) = libraries::most_common(named) {
                alternate = std::mem::replace(&mut title, named);
            }
        }
        if !series.is_empty() && series_key(&alternate) == series_key(&series) {
            alternate.clear();
        }
        let key = title_key(&title, &[]);
        if title_key(&alternate, &[]) == key
            || alternate.to_lowercase() == title.to_lowercase()
        {
            alternate.clear();
        }
        let unnamed = !key.contains(&series_key(&series));
        let touched =
            book.library_cover.is_some_and(|cover| cover.language == self.language);
        if touched && alternate.is_empty() && series_position > 0 && unnamed {
            alternate = format!("{series} {series_position}. {title}");
        }
        let unclaimed = self.unclaimed_cover(&records, book);
        let english = self.best_cover(&records, &key, 0, book).max(unclaimed);
        let native = match self.language {
            0 => english,
            language => self.best_cover(&records, &key, language, book),
        };
        let weak = native.is_some_and(|(_, year, _)| (1..MODERN_EDITION).contains(&year));
        let preferred = if weak { native.max(english) } else { native };
        let fallback = book.covers.iter().copied().find(|&cover| cover > 0);
        let cover = preferred.or(english).map(|(_, _, cover)| cover).or(fallback);
        let code = LANGUAGES[self.language];
        let title = self.unshouted(title, &records, code);
        let title = with_first_capital(&with_small_words(&title, code), code);
        let (title, alternate) = match indic_script(&title, code) {
            Some(script) if alternate.is_empty() => (script, title),
            Some(script) => (script, alternate),
            None => (title, alternate),
        };
        Entry {
            book: index,
            cover: cover.unwrap_or(0),
            title,
            alternate,
            series,
            series_position,
            score: book.scores[self.language],
            sticky: None,
            displaced: None,
            local_title: !local.is_empty(),
        }
    }
}

pub fn candidates(
    books: &[Book],
    titles: &Titles,
    authors: &Authors,
    language: usize,
    previous: Option<&State>,
) -> Vec<Entry> {
    let resolver = Resolver { titles, language };
    let indexes: Vec<usize> = (0..books.len()).collect();
    let resolved = parallel::map(&indexes, |&index| {
        let book = &books[index];
        let sticky = previous.and_then(|state| state.pack_of(book.work));
        if !book.eligible[language] && sticky.is_none() {
            return None;
        }
        let entry = resolver.resolve(index, book);
        if is_bad_title(&entry.title) {
            return None;
        }
        (entry.local_title || sticky.is_some()).then_some(Entry { sticky, ..entry })
    });
    let mut entries: Vec<Entry> = resolved.into_iter().flatten().collect();
    let writer = |entry: &Entry| {
        let author = books[entry.book].authors.first().and_then(|&id| authors.get(id));
        author.map_or(String::new(), |author| libraries::writer_key(author.name))
    };
    let writers: Vec<String> = entries.iter().map(writer).collect();
    adopt_series(&mut entries, &writers);
    entries.sort_by(|a, b| {
        let stickiness = b.sticky.is_some().cmp(&a.sticky.is_some());
        stickiness.then(b.score.total_cmp(&a.score)).then(a.book.cmp(&b.book))
    });
    let mut seen: HashMap<_, Vec<u16>> = HashMap::new();
    let touched = |entry: &Entry| {
        let cover = books[entry.book].library_cover;
        cover.is_some_and(|cover| cover.language == language)
    };
    let guarded = entries.iter().any(touched);
    let mut matched: HashMap<(String, String, u16), bool> = HashMap::new();
    entries.retain(|entry| {
        let book = &books[entry.book];
        let names: Vec<&str> = book
            .authors
            .iter()
            .filter_map(|&id| authors.get(id))
            .map(|author| author.name)
            .collect();
        let writer = names.first().map(|name| libraries::writer_key(name));
        let author = writer.clone().or_else(|| book.authors.first().map(u32::to_string));
        let position = entry.series_position;
        let positions =
            seen.entry((title_key(&entry.title, &names), author)).or_default();
        let volume =
            position > 0 && !positions.contains(&position) && !positions.contains(&0);
        let fresh = positions.is_empty() || volume;
        positions.push(position);
        let writer = writer.filter(|_| guarded);
        let title = || libraries::match_key(&entry.title);
        let library_key = writer.map(|writer| (title(), writer, position));
        let library_key = library_key
            .filter(|(title, writer, _)| !title.is_empty() && !writer.is_empty());
        let repeated = library_key.is_some_and(|library_key| {
            let earlier = matched.get(&library_key).copied();
            matched.insert(library_key, earlier.unwrap_or(false) || touched(entry));
            earlier.is_some_and(|earlier| earlier || touched(entry))
        });
        fresh && !repeated || entry.sticky.is_some()
    });
    let is_library = |entry: &Entry| !is_open_library(books[entry.book].work);
    let read = entries.iter().filter(|entry| {
        let book = &books[entry.book];
        !is_library(entry) && book.signal.readers() > 0
    });
    let reader_floor = read.map(|entry| entry.score).fold(f32::INFINITY, f32::min);
    let rank = |entry: &Entry| match is_library(entry) {
        true => entry.score.min(reader_floor),
        false => entry.score,
    };
    entries.sort_by(|a, b| {
        let by_rank = rank(b).total_cmp(&rank(a));
        by_rank.then(is_library(a).cmp(&is_library(b))).then(a.book.cmp(&b.book))
    });
    entries
}

fn shares_most_isbns(left: &[u32], right: &[u32]) -> bool {
    let (small, large) =
        if left.len() <= right.len() { (left, right) } else { (right, left) };
    let shared = small.iter().filter(|isbn| large.binary_search(isbn).is_ok()).count();
    shared * 2 > small.len()
}

pub fn merge_duplicates(
    entries: &mut Vec<Entry>,
    books: &[Book],
    isbns: &Isbns,
    language: usize,
) -> Vec<(u32, u32)> {
    let work = |entry: &Entry| books[entry.book].work;
    let subtitle = |entry: &Entry| libraries::match_key(&books[entry.book].subtitle);
    let duplicate = |kept: &Entry, entry: &Entry| {
        let volumes = [kept.series_position, entry.series_position];
        let subtitles = [subtitle(kept), subtitle(entry)];
        let editions = [kept, entry].map(|entry| isbns.of(work(entry), language));
        (volumes.contains(&0) || volumes[0] == volumes[1])
            && (subtitles.iter().any(String::is_empty) || subtitles[0] == subtitles[1])
            && shares_most_isbns(editions[0], editions[1])
    };
    let mut groups: HashMap<(String, u32), Vec<usize>> = HashMap::new();
    let mut aliases = Vec::new();
    let mut dropped = vec![false; entries.len()];
    for (index, entry) in entries.iter().enumerate() {
        let Some(&author) = books[entry.book].authors.first() else {
            continue;
        };
        let title = libraries::spaceless_key(&entry.title);
        if title.is_empty() {
            continue;
        }
        let kept = groups.entry((title, author)).or_default();
        match kept.iter().find(|&&other| duplicate(&entries[other], entry)) {
            Some(&other) => {
                dropped[index] = true;
                aliases.push((work(entry), work(&entries[other])));
            }
            None => kept.push(index),
        }
    }
    let mut index = 0;
    entries.retain(|_| {
        index += 1;
        !dropped[index - 1]
    });
    aliases
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_titles_take_the_wikidata_label_of_their_catalogue() {
        let french = crate::language_index("fr");
        let polish = crate::language_index("pl");
        let english = crate::language_index("en");
        let localized = |title, label, language| localized_title(title, label, language);
        assert_eq!(
            localized("The Hobbit", "Le Hobbit", french).as_deref(),
            Some("Le Hobbit")
        );
        assert_eq!(
            localized("The years", "Lata (powieść Virginii Woolf)", polish).as_deref(),
            Some("Lata")
        );
        assert_eq!(localized("The Danish Girl", "The Danish Girl", french), None);
        assert_eq!(localized("Le Hobbit", "Bilbo le Hobbit", french), None);
        assert_eq!(localized("The Hobbit", "Le Hobbit", english), None);
    }

    #[test]
    fn romanised_titles_take_the_label_in_the_catalogues_script() {
        let code = |code: &str| crate::language_index(code);
        let localized = |title, label, language| localized_title(title, label, language);
        let cases = [
            ("ha-Aḥim Ḳaramazov", "האחים קרמזוב", "he"),
            ("I ha-maṭmon", "אי המטמון", "he"),
            ("Hari Butor Wa Sajin Azkaban", "هاري بوتر وسجين أزكابان", "ar"),
            ("I farma ton zoon", "Η Φάρμα των Ζώων", "el"),
            ("Alisa v kraïni chudes", "Аліса у Дивокраї", "uk"),
            ("Khamlet", "Хамлет", "bg"),
            ("Garri Potter i filosofskii kamen'", "Гарри Поттер", "ru"),
            ("Animal Farm", "動物農場", "ja"),
            ("Tongmul nongjang", "동물 농장", "ko"),
            ("Jin yin dao", "金銀島", "zh"),
            ("Rica daida, puara daida", "रिच डैड पुअर डैड", "hi"),
            ("Macbeth", "మక్బెత్", "te"),
        ];
        for (title, label, language) in cases {
            assert_eq!(localized(title, label, code(language)).as_deref(), Some(label));
        }
        assert_eq!(localized("Остров сокровищ", "Остров Сокровищ", code("ru")), None);
        assert_eq!(localized("Гарри Поттер", "Harry Potter", code("ru")), None);
        assert_eq!(localized("Ostrvo s blagom", "Острво са благом", code("sr")), None);
    }

    #[test]
    fn romanised_edition_titles_never_replace_one_in_the_catalogues_script() {
        let cases = [
            ("he", "האחים קרמזוב", "ha-Aḥim Ḳaramazov"),
            ("ru", "Братья Карамазовы", "Bratʹi︠a︡ Karamazovy"),
            ("ja", "カラマーゾフの兄弟", "Karamāzofu no kyōdai"),
        ];
        for (code, native, romanised) in cases {
            let language = crate::language_index(code);
            let mut titles = Titles::default();
            for year in [1956, 1971] {
                titles.add((7, language as u8), romanised, ("", 0), year);
            }
            titles.sort();
            let resolver = Resolver { titles: &titles, language };
            let records: Vec<&TitleRecord> = titles.of(7).iter().collect();
            let chosen = |title| resolver.choose_title(title, "", &records).0;
            assert_eq!(chosen(native), native);
            assert_eq!(chosen("Brothers Karamazov"), romanised);
        }
    }

    #[test]
    fn publisher_placeholders_dropped() {
        assert_eq!(publisher_name(" Carlsen, "), "Carlsen");
        assert_eq!(publisher_name("[Verlag nicht ermittelbar]"), "");
        assert_eq!(publisher_name("S.n."), "");
    }

    #[test]
    fn new_scripts_tokenized_like_the_app() {
        assert_eq!(tokenize("Żółw příliš"), ["zolw", "prilis"]);
        assert_eq!(
            tokenize("Hjælp Őszi Științe Işık Đurđica"),
            ["hjalp", "oszi", "stiinte", "isik", "durdica"]
        );
        assert_eq!(tokenize("채식주의자 - 한강"), ["채식주의자", "한강"]);
        assert_eq!(tokenize(&"a".repeat(30)), ["a".repeat(24), "a".repeat(6)]);
        assert_eq!(detect_language("채식주의자"), Some(crate::language_index("ko")));
        assert_eq!(isbn_language("9788327154491"), Some(crate::language_index("pl")));
        assert_eq!(isbn_language("9789510396358"), Some(crate::language_index("fi")));
    }

    #[test]
    fn japanese_and_baltic_tokenized_like_the_app() {
        assert_eq!(
            tokenize("ノルウェイの森"),
            ["ノル", "ルウ", "ウェ", "ェイ", "イの", "の森"]
        );
        assert_eq!(
            tokenize("ハリー・ポッターと賢者の石"),
            [
                "ハリ", "リー", "ポッ", "ッタ", "ター", "ーと", "と賢", "賢者", "者の",
                "の石"
            ]
        );
        assert_eq!(tokenize("1Q84 村上春樹"), ["1q84", "村上", "上春", "春樹"]);
        assert_eq!(tokenize("Ｈａｒｒｙ 猫"), ["harry", "猫"]);
        assert_eq!(tokenize("Dvēseļu putenis"), ["dveselu", "putenis"]);
        assert_eq!(tokenize("Žalgirio mūšis"), ["zalgirio", "musis"]);
        assert_eq!(tokenize("채식주의자"), ["채식주의자"]);
        assert_eq!(detect_language("海辺のカフカ"), Some(crate::language_index("ja")));
        assert_eq!(isbn_language("9784101001616"), Some(crate::language_index("ja")));
        assert_eq!(isbn_language("9789934151005"), Some(crate::language_index("lv")));
        assert_eq!(isbn_language("9786094661234"), None);
        for (isbn, language) in [
            ("9788702311143", "da"),
            ("9788205142015", "no"),
            ("9789634798279", "hu"),
            ("9786155783715", "hu"),
            ("9789734600007", "ro"),
            ("9786060000006", "ro"),
            ("9789750800009", "tr"),
            ("9786050000009", "tr"),
            ("9786250000007", "tr"),
            ("9789530000001", "hr"),
        ] {
            assert_eq!(isbn_language(isbn), Some(crate::language_index(language)));
        }
        assert_eq!(isbn_language("9788475888989"), Some(crate::language_index("es")));
        let (danish, norwegian) =
            (crate::language_index("da"), crate::language_index("no"));
        assert_eq!(target_language("/languages/nob"), Some(norwegian));
        assert_eq!(target_language("scr"), Some(crate::language_index("hr")));
        assert_eq!(language_bit("nno"), language_bit("nor"));
        assert_ne!(language_bit("cat"), OTHER_LANGUAGE);
        assert!(!is_foreign_title("Hvad nu, lille mand", norwegian));
        assert!(is_foreign_title("Och sen då", danish));
        assert_eq!(detect_language("Jeg ved ikke hvor hun er"), None);
    }

    #[test]
    fn baltic_stop_words_belong_to_one_language() {
        let latvian = crate::language_index("lv");
        let lithuanian = SOURCE_LANGUAGES.iter().position(|&code| code == "lt");
        let lithuanian = lithuanian.expect("lt");
        for (language, list) in STOP_WORDS.iter().enumerate() {
            for word in list.split_whitespace() {
                let owners = stop_word_languages(word);
                if owners & (1 << latvian | 1 << lithuanian) != 0 {
                    assert_eq!(owners, 1 << language, "{word}");
                }
            }
        }
        assert!(!is_foreign_title("Un nouvel ami", crate::language_index("fr")));
    }

    #[test]
    fn titles_with_only_small_words_are_not_foreign() {
        let foreign = |title, code| is_foreign_title(title, crate::language_index(code));
        assert!(!foreign("Чувство и чувствительность", "ru"));
        assert!(!foreign("Цветы на чердаке", "ru"));
        assert!(!foreign("Сніданок у Тіффані", "uk"));
        assert!(!foreign("Старецът и морето", "bg"));
        assert!(!foreign("Storia del cinema italiano", "it"));
        assert!(foreign("Чувство и чувствительность", "uk"));
        assert!(foreign("El amor en los tiempos", "it"));
    }

    #[test]
    fn source_languages_start_with_catalogue_languages() {
        assert_eq!(&SOURCE_LANGUAGES[..crate::LANGUAGE_COUNT], &crate::LANGUAGES[..]);
        let portuguese =
            detect_language("não uma os com dos são foi ele ela").expect("pt");
        assert_eq!(SOURCE_LANGUAGES[portuguese], "pt");
    }

    #[test]
    fn isbn_keys_round_trip_and_udc_names_languages() {
        let key = isbn_key("978-3-8339-1131-6").expect("key");
        assert_eq!(isbn13(key), "9783833911316");
        assert_eq!(udc_language("821.111-31"), Some("eng"));
        assert_eq!(udc_language("821.112.2-3"), Some("ger"));
        assert_eq!(udc_language("821.172-93"), Some("lit"));
        assert_eq!(udc_language("94(474.5)"), None);
    }

    #[test]
    fn collections_rejected() {
        for title in [
            "Harry Potter 1-7",
            "Harry Potter Boxed Set",
            "Die Tribute von Panem. Gesamtausgabe",
            "The Lord of the Rings Trilogy",
            "Twilight Saga Complete Collection",
            "Sherlock Holmes 1-4",
        ] {
            assert!(is_bad_title(title), "{title}");
        }
        for title in [
            "Catch-22",
            "Nineteen Eighty-Four",
            "Europe 1914-1918",
            "Brave New World",
            "Harry Potter and the Goblet of Fire",
            "Volume One",
        ] {
            assert!(!is_bad_title(title), "{title}");
        }
    }

    #[test]
    fn volume_prefixes_stripped() {
        for (title, series, expected, volume) in [
            (
                "Gregs Tagebuch 01 . Von Idioten umzingelt!",
                "Gregs Tagebuch",
                "Von Idioten umzingelt!",
                1,
            ),
            (
                "Gregs Tagebuch 02. Gibt's Probleme?",
                "Gregs Tagebuch",
                "Gibt's Probleme?",
                2,
            ),
            ("Beast Quest 52 - Silver", "Beast Quest", "Silver", 52),
            ("Star Trek Voyager. 16. Gestrandet", "Star Trek Voyager", "Gestrandet", 16),
            ("Band 2: Das Geheimnis im Finsterbau", "", "Das Geheimnis im Finsterbau", 2),
            ("Buch 1: Verpestet", "The Extinction Cycle", "Verpestet", 1),
            ("Warriors 3: Forest of Secrets", "warriors", "Forest of Secrets", 3),
        ] {
            let stripped = without_volume_prefix(title, series);
            assert_eq!(stripped, Some((expected.to_string(), volume)), "{title}");
        }
        for (title, series) in [
            ("Gregs Tagebuch Spezial 1. Mach's selbst", "Gregs Tagebuch"),
            ("Eragon: Das Vermächtnis der Drachenreiter", "Eragon"),
            ("Gregs Tagebuch 3", "Gregs Tagebuch"),
            ("Das 8. Geständnis", ""),
            ("Gregs Tagebuch 1 Von Idioten umzingelt!", "Gregs Tagebuch"),
            ("Bandit 2: Rache", ""),
            ("Die Gabel, die Hexe und der Wurm. Band 1 : Eragon", ""),
            ("Band 14: (berührende Pferde-Reihe ab 10 Jahren)", ""),
            ("Band 06 (deutsche Ausgabe)", ""),
        ] {
            assert_eq!(without_volume_prefix(title, series), None, "{title}");
        }
    }

    #[test]
    fn titles_tidied() {
        for (title, expected) in [
            ("Die Darwin-Kinder (German Edition)", "Die Darwin-Kinder"),
            ("Jenseits des Horizonts. Roman.", "Jenseits des Horizonts"),
            (
                "Die Geschichte der Kinder Hurins. Erzählung.",
                "Die Geschichte der Kinder Hurins",
            ),
            (
                "Mord auf Rezept. Ein Fall für Mrs. Murphy.",
                "Mord auf Rezept. Ein Fall für Mrs. Murphy",
            ),
            ("Die  Frau im Dunkel", "Die Frau im Dunkel"),
            ("Flug nach Arras.", "Flug nach Arras"),
            ("Hallo Mr.", "Hallo Mr."),
            ("Ludwig XIV.", "Ludwig XIV."),
            ("Lost Souls Ltd.", "Lost Souls Ltd."),
            ("Mädchen, Frau etc.", "Mädchen, Frau etc."),
            (
                "Lila lässt die Funken fliegen. (Ab 8 J.).",
                "Lila lässt die Funken fliegen. (Ab 8 J.).",
            ),
            ("Wait...", "Wait..."),
            ("Roman eines Schicksallosen", "Roman eines Schicksallosen"),
        ] {
            assert_eq!(tidy_title(title), expected);
        }
    }

    #[test]
    fn isbns_keyed() {
        let key = Some(43_902_348);
        assert_eq!(isbn_key("9780439023481"), key);
        assert_eq!(isbn_key("978-0-439-02348-1"), key);
        assert_eq!(isbn_key("0439023483"), key);
        assert_eq!(isbn_key("043902348X"), key);
        assert_eq!(isbn_key("9791032305690"), Some(1_103_230_569));
        for invalid in ["9780439023482", "1234567890123", "12345", "97804390234AB"] {
            assert_eq!(isbn_key(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn descriptions_cleaned() {
        let lone = "\"Who is Matigari? He is young or old, dead or living. \
                    These are the questions asked by the people of a country.";
        assert!(!clean_description(lone).starts_with('"'));
        let cited = "The Commitments (1987) is a novel by Roddy Doyle.[2] It is \
                     about a band of unemployed young people in Dublin, Ireland.";
        assert!(!clean_description(cited).contains("[2]"));
        let emphasis = "**Leaves of Grass** is a poetry collection by the American \
                        poet Walt Whitman, first published in 1855 at his own expense.";
        assert!(!clean_description(emphasis).contains('*'));
        let subjects = "Drug traffic -- Iran - History; Drug control -- Iran - \
                        History; Drug abuse -- Iran -- Prevention.";
        assert!(clean_description(subjects).is_empty());
        let tail = "\"A young man returns to the village of his birth and finds it \
                    changed beyond recognition by the war.\" -- back cover.";
        let cleaned = clean_description(tail);
        assert_eq!(
            cleaned,
            "A young man returns to the village of his birth and finds it changed \
             beyond recognition by the war."
        );
    }

    #[test]
    fn reader_comments_dropped() {
        for comment in [
            "It is verry funny to read and it is cool",
            "this is the only truly psychedelic book I've ever read.",
            "This book is the best! I loved it and I wanted to read more!",
            "This is a very good book I read in the past. I hope to read it again.",
            "Great book about all the facets of sound. The book is a must read.",
            "xix, 442 p., p. of plates : 26 cm",
        ] {
            assert!(clean_description(comment).is_empty(), "{comment}");
        }
        for blurb in [
            "Four teenaged friends go out for a practice drive one night when the driver \
             hits and possibly kills a pedestrian.",
            "I'd always dreamed of my wedding day. But not like this. Not looking \
             into the eyes of the man who betrayed me.",
            "\"I think you have something to say to me, Papa,\" Salena said tautly, and \
             the train pulled out of the Monte Carlo station into the night.",
            "Franklin's favorite blanket is missing. He searches everywhere because he \
             can't sleep without it.",
        ] {
            assert!(!clean_description(blurb).is_empty(), "{blurb}");
        }
    }

    #[test]
    fn source_languages_detected() {
        for (language, text) in [
            ("en", "The story of a girl who was lost and found by her father."),
            ("es", "La historia de una niña que fue encontrada por su padre."),
            ("pt", "A história de uma menina que não foi encontrada pelo seu pai."),
            ("it", "La storia di una ragazza che non è stata trovata dal suo papà."),
            ("nl", "Het verhaal van een meisje dat niet werd gevonden door haar vader."),
            (
                "sv",
                "Två väninnor är ute och vandrar när en av dem inte kommer hem till byn.",
            ),
            (
                "da",
                "Hans Thomas og faren rejser til Grækenland, \
                 og han har ikke fortalt hvad de skal efter.",
            ),
            (
                "no",
                "Hans Thomas og faren reiser til Hellas, \
                 og han har ikke fortalt hva de skal etter.",
            ),
            ("hu", "Egy fiú és az apja története, akik nem találják már az utat."),
            (
                "ro",
                "Povestea unui băiat și a tatălui său, care pleacă în Grecia pentru o vară.",
            ),
            (
                "tr",
                "Bir çocuk ve babası için Yunanistan yolculuğu çok uzun bir yaz gibi geçer.",
            ),
            (
                "hr",
                "Priča o dječaku koji je s ocem otputovao u Grčku, ali još nije našao majku.",
            ),
            (
                "ca",
                "La història d'un noi que viatja amb el seu pare i també troba la seva mare.",
            ),
        ] {
            let detected = detect_language(text).map(|index| SOURCE_LANGUAGES[index]);
            assert_eq!(detected, Some(language), "{text}");
        }
    }

    #[test]
    fn titles_stripped_of_catalogue_noise() {
        for (title, expected) in [
            ("\u{98}Le \u{9c}petit sapin", "Le petit sapin"),
            ("Rozkosz / Gabriele d'Annunzio ; z włoskiego przełożył", "Rozkosz"),
            ("Byłem--", "Byłem"),
            ("Framgångens pris ;", "Framgångens pris"),
            ("Just kids [Imported] [Paperback]", "Just kids"),
            ("Kim (Standard Edition)", "Kim"),
            ("Kim - Illustrated Edition", "Kim"),
            ("Waylander (Drenai Tales, Book 4)", "Waylander"),
            ("Sapphique (Incarceron #2)", "Sapphique"),
            ("1Q84, Book 1", "1Q84"),
            ("Mia paket #3", "Mia paket"),
            ("[Dina Rubina", "Dina Rubina"),
            ("Humboldts gÃ¥va", "Humboldts gåva"),
            ("Mia\u{200b}  paket &#63;", "Mia paket ?"),
            ("Das Buch (Band 2)", "Das Buch (Band 2)"),
        ] {
            assert_eq!(tidy_title(title), expected, "{title}");
        }
    }

    #[test]
    fn junk_titles_rejected() {
        for title in ["Hardcover", "www.laska.cz", "9788375780123", "Box Books Bundle"] {
            assert!(is_bad_title(title), "{title}");
        }
        assert!(!is_bad_title("Der Hobbit"));
    }

    #[test]
    fn literature_study_aids_rejected() {
        for title in [
            "Summary of Quiet by Susan Cain",
            "Fiche de lecture Les Hauts de Hurlevent",
            "Guía de lectura de Platero y yo",
            "Lektürehilfen Wolfgang Herrndorf Tschick",
            "Auerhaus. Königs Erläuterungen",
            "Study Guide for Principles of Microeconomics",
        ] {
            assert!(is_bad_title(title), "{title}");
        }
        assert!(!is_bad_title("A Summary of Days"));
    }

    #[test]
    fn description_placeholders_dropped() {
        let sentence =
            "Eine lange Geschichte über zwei Schwestern, die ihr Dorf verlassen. ";
        let truncated = format!("{sentence}{sentence}Und dann kam der Winter mit...");
        let placeholders = [
            "This is a duplicate. Please update your lists. See",
            "Redirected to another work in the catalogue.",
            "Short.",
            "Amazon.com Review A fine tale of two sisters leaving home.",
        ];
        for placeholder in placeholders {
            assert!(clean_description(placeholder).is_empty(), "{placeholder}");
        }
        assert!(clean_description(&truncated).ends_with("verlassen."));
        let cut = format!("{sentence}\n\n---------- German-language description: Hallo");
        assert!(!clean_description(&cut).contains("German-language"));
        let looping = "Hän oli vain yksi niistä. ".repeat(6);
        assert!(clean_description(&looping).is_empty());
        let marked = format!("• {sentence}");
        assert!(clean_description(&marked).starts_with("Eine"));
    }

    #[test]
    fn series_listed_in_alternate_title_adopted() {
        let found = listed_series("Pendragon 1. Taliesin", "Taliesin");
        assert_eq!(found, Some(("Pendragon".to_string(), 1)));
        let publisher =
            listed_series("Heyne Reihe 8449; Sprawl 1. Neuromancer", "Neuromancer");
        assert_eq!(publisher, Some(("Sprawl".to_string(), 1)));
        assert_eq!(listed_series("Pendragon 1. Taliesin", "Merlin"), None);
    }

    #[test]
    fn series_prefix_needs_separator_and_real_title() {
        assert_eq!(
            without_series_prefix("Warrior Cats - In die Wildnis", "Warrior Cats"),
            "In die Wildnis"
        );
        for title in [
            "Scott Pilgrim's Precious Little Life",
            "Vinland Saga: Book Twelve",
            "Raider/Border Law",
            "Discworld: 2",
        ] {
            let series = title.split(['\'', '/', ':']).next().unwrap_or_default();
            assert_eq!(without_series_prefix(title, series), title);
        }
    }

    #[test]
    fn eponymous_opener_loses_bracketed_volume() {
        let title =
            "The Mysterious Benedict Society (The Mysterious Benedict Society #1)";
        let tail = tail_series(title);
        assert_eq!(tail, Some(("The Mysterious Benedict Society".to_string(), 1)));
        assert_eq!(tidy_title(title), "The Mysterious Benedict Society");
    }

    #[test]
    fn series_name_tail_dropped_once_known() {
        let title = "The Lightning Thief (Percy Jackson)";
        assert_eq!(without_series_tail(title, "Percy Jackson"), "The Lightning Thief");
        assert_eq!(without_series_tail(title, "Redwall"), title);
    }

    #[test]
    fn series_kept_from_stripped_title_tails() {
        let drenai = tail_series("Waylander (Drenai Tales, Book 4)");
        assert_eq!(drenai, Some(("Drenai Tales".to_string(), 4)));
        let incarceron = tail_series("Sapphique (Incarceron #2)");
        assert_eq!(incarceron, Some(("Incarceron".to_string(), 2)));
        assert_eq!(tail_series("1Q84, Book 1"), Some(("1Q84".to_string(), 1)));
        let manga = tail_series("Soul Eater, Vol. 3");
        assert_eq!(manga, Some(("Soul Eater".to_string(), 3)));
        let unit = tail_series("Wait for Dark (Bishop/Special Crimes Unit Book 5)");
        assert_eq!(unit, Some(("Bishop/Special Crimes Unit".to_string(), 5)));
        assert_eq!(tail_series("Das Buch (Band 2)"), None);
    }

    #[test]
    fn low_content_titles_spare_real_books() {
        for title in ["Diary", "Tagebuch", "Journal", "Cuaderno gris"] {
            assert!(!is_bad_title(title), "{title}");
        }
        for title in ["Notebook", "Cuaderno", "Carnet de Notes", "Diabetes Tagebuch"] {
            assert!(is_bad_title(title), "{title}");
        }
    }

    #[test]
    fn descriptions_without_sentence_break_kept_whole() {
        let text = "Ein kurzer Klappentext ohne Satzende und mit Auslassung...";
        assert_eq!(clean_description(text), text);
        let quoted = "Sie sagte: „Komm mit, wir gehen jetzt gemeinsam nach Hause.“";
        assert_eq!(clean_description(quoted), quoted);
    }

    #[test]
    fn finnish_titles_with_shared_estonian_words_stay_local() {
        let finnish = crate::language_index("fi");
        assert!(!is_foreign_title("Harry Potter ja viisasten kivi", finnish));
        assert!(is_foreign_title("Harry Potter and the Philosopher's Stone", finnish));
    }

    #[test]
    fn telugu_detected_tokenized_and_titled_natively() {
        let telugu = crate::language_index("te");
        assert_eq!(detect_language("వేయి పడగలు"), Some(telugu));
        assert_eq!(tokenize("వేయి పడగలు - విశ్వనాథ"), ["వేయి", "పడగలు", "విశ్వనాథ"]);
        assert!(is_native_script("వేయి పడగలు", telugu));
        assert!(is_native_script("Veyi padagalu", telugu));
        assert!(!is_native_script("వేయి పడగలు", crate::language_index("en")));
        assert!(!clean_description("విశ్వనాథ సత్యనారాయణ రాసిన నవల.").is_empty());
    }

    #[test]
    fn hindi_detected_and_tokenized() {
        let hindi = crate::language_index("hi");
        assert_eq!(detect_language("बड़े घर की बेटी"), Some(hindi));
        assert_eq!(tokenize("गोदान - प्रेमचंद"), ["गोदान", "प्रेमचंद"]);
        assert!(is_native_script("गोदान", hindi));
        assert!(!clean_description("प्रेमचंद का सबसे प्रसिद्ध उपन्यास।").is_empty());
    }

    #[test]
    fn books_only_in_telugu_ranked_above_translated_classics() {
        let telugu = crate::language_index("te");
        let traits = Traits {
            has_author: true,
            good_title: true,
            has_subjects: true,
            bad_subject: false,
            has_description: false,
            has_cover: false,
        };
        let facts = |code: &str, language: usize, languages: u64| {
            let mut language_editions = [0; LANGUAGE_COUNT];
            language_editions[language] = 1;
            let languages = languages | language_bit(code);
            Facts { languages, language_editions, ..Facts::default() }
        };
        let signal = Signal::default();
        let native = score(&traits, &facts("tel", telugu, 0), &signal, telugu);
        let both_languages = facts("tel", telugu, language_bit("eng"));
        let translated = score(&traits, &both_languages, &signal, telugu);
        assert!(native - translated > NATIVE_BONUS - 45.0);
        let english = crate::language_index("en");
        let english_only = score(&traits, &facts("eng", english, 0), &signal, english);
        assert!(native - english_only > NATIVE_BONUS - 1.0);
    }

    #[test]
    fn translated_editions_with_an_isbn_list_the_book_in_their_language() {
        let (english, german) =
            (crate::language_index("en"), crate::language_index("de"));
        let traits = Traits {
            has_author: true,
            good_title: true,
            has_subjects: true,
            bad_subject: false,
            has_description: false,
            has_cover: false,
        };
        let facts = |translated_languages: u64| {
            let mut language_editions = [0; LANGUAGE_COUNT];
            language_editions[english] = 10;
            language_editions[german] = 1;
            Facts {
                editions: 11,
                languages: language_bit("eng") | language_bit("ger"),
                language_editions,
                translated_languages,
                flags: FLAG_READABLE | FLAG_ISBN,
                ..Facts::default()
            }
        };
        let signal = Signal::default();
        let eligible = |translated_languages: u64, language: usize| {
            is_eligible(&traits, &facts(translated_languages), &signal, language)
        };
        let both = 1 << english | 1 << german;
        assert!(score(&traits, &facts(both), &signal, german) < MIN_SCORE);
        assert!(eligible(both, english));
        assert!(eligible(both, german));
        assert!(!eligible(1 << english, german));
    }

    #[test]
    fn scanned_telugu_books_without_isbn_eligible() {
        let traits = Traits {
            has_author: true,
            good_title: true,
            has_subjects: false,
            bad_subject: false,
            has_description: false,
            has_cover: false,
        };
        let scanned = |code: &str, language: usize, flags: u8| {
            let mut language_editions = [0; LANGUAGE_COUNT];
            language_editions[language] = 1;
            Facts {
                editions: 1,
                languages: language_bit(code),
                language_editions,
                flags: FLAG_READABLE | flags,
                ..Facts::default()
            }
        };
        let signal = Signal::default();
        let telugu = crate::language_index("te");
        let english = crate::language_index("en");
        let eligible = |code, language, flags| {
            is_eligible(&traits, &scanned(code, language, flags), &signal, language)
        };
        assert!(eligible("tel", telugu, FLAG_SCAN));
        assert!(!eligible("tel", telugu, 0));
        assert!(!eligible("eng", english, FLAG_SCAN));
    }

    #[test]
    fn romanised_korean_detected() {
        assert!(is_romanised_korean("Ŭiryo munje ŭi yullijŏk sŏngchʻal"));
        assert!(!is_romanised_korean("의료 문제의 윤리적 성찰"));
    }

    #[test]
    fn tally_prefers_cased_spelling() {
        let ballot = |spelling| ("dragon island".to_string(), spelling, 0);
        let ballots = vec![
            ballot("DRAGON ISLAND"),
            ballot("DRAGON ISLAND"),
            ballot("Dragon Island"),
        ];
        assert_eq!(tally(ballots).unwrap().spelling, "Dragon Island");
    }

    #[test]
    fn tally_keeps_the_article_reprints_drop() {
        let ballots = |articles: usize| {
            let named = |spelling| ("harbour".to_string(), spelling, 0);
            let mut ballots = vec![named("Harbour"); 10 - articles];
            ballots.extend(vec![named("The Harbour"); articles]);
            ballots
        };
        assert_eq!(tally(ballots(3)).unwrap().spelling, "The Harbour");
        assert_eq!(tally(ballots(1)).unwrap().spelling, "Harbour");
    }

    #[test]
    fn words_two_languages_share_do_not_make_a_title_foreign() {
        let foreign = |title, code| is_foreign_title(title, crate::language_index(code));
        for (title, code) in [
            ("Bridge over Water", "en"),
            ("Es regnet heute Nacht", "de"),
            ("Sommar eller vinter", "sv"),
            ("Il giardino segreto", "it"),
            ("Cartas para Ana", "pt"),
            ("Wandelen in Utrecht", "nl"),
        ] {
            assert!(!foreign(title, code), "{title}");
        }
        assert!(foreign("The Cat in the Garden", "de"));
        assert!(foreign("Waiting on Him", "it"));
        assert!(foreign("Die Farbe der Nacht", "sv"));
    }

    #[test]
    fn function_words_are_small_where_only_names_are_capitalized() {
        assert_eq!(with_small_words("Marcher Sur Elle", "fr"), "Marcher sur elle");
        assert_eq!(with_small_words("Le Jardin Du Voisin", "fr"), "Le Jardin du Voisin");
        assert_eq!(with_small_words("Ida: Una Vida", "es"), "Ida: Una Vida");
        for (title, code) in [
            ("Viaje a Los Angeles", "es"),
            ("Of Cats And Dogs", "en"),
            ("MARCHER DANS LE JARDIN", "fr"),
        ] {
            assert_eq!(with_small_words(title, code), title);
        }
    }

    #[test]
    fn titles_start_with_a_capital_unless_the_word_is_written_small() {
        assert_eq!(with_first_capital("ligger här", "sv"), "Ligger här");
        for (title, code) in [("iKnow it", "en"), ("ha-Derekh", "he"), ("a", "en")] {
            assert_eq!(with_first_capital(title, code), title);
        }
    }

    #[test]
    fn remarks_about_the_edition_are_not_part_of_a_title() {
        assert_eq!(tidy_title("Det stille hus (jubileumsutgave)"), "Det stille hus");
        assert_eq!(tidy_title("Nordpolen (en expedition)"), "Nordpolen (en expedition)");
        assert_eq!(tidy_title("La casa azul (Edición especial)"), "La casa azul");
        assert_eq!(tidy_title("Det stille hus [Norwegian text]"), "Det stille hus");
        assert_eq!(tidy_title("La casa (azul)"), "La casa (azul)");
        for (title, expected) in [
            ("Soil and Water, Third Edition", "Soil and Water"),
            ("Soil and Water 12th Edition", "Soil and Water"),
            ("Soil and Water: Revised and Updated Edition.", "Soil and Water"),
            ("Soil and Water, 2nd ed.", "Soil and Water"),
            ("Soil and Water, New International Edition", "Soil and Water"),
            ("The Second Edition", "The Second Edition"),
            ("Murder in the First Edition", "Murder in the First Edition"),
            ("Tollander's Second Edition", "Tollander's Second Edition"),
            ("A New Edition", "A New Edition"),
            ("Uncle Ed", "Uncle Ed"),
            ("Rock, Paper, Ed", "Rock, Paper, Ed"),
            ("[Letters from the coast]", "Letters from the coast"),
            ("[Letters] from [the coast]", "[Letters] from [the coast]"),
        ] {
            assert_eq!(tidy_title(title), expected);
        }
    }

    #[test]
    fn volumes_with_one_title_are_told_apart_by_their_number() {
        let book = |author| Book { authors: vec![author], ..Book::default() };
        let books = [book(1), book(1), book(2), book(3), book(3)];
        let entry = |book, title: &str, series_position| Entry {
            book,
            title: title.to_string(),
            series_position,
            ..Entry::default()
        };
        let mut entries = [
            entry(0, "Harbour", 1),
            entry(1, "Harbour", 2),
            entry(2, "Harbour", 1),
            entry(3, "Island", 1),
            entry(4, "Island", 0),
        ];
        number_volumes(&mut entries, &books);
        let titles = entries.each_ref().map(|entry| entry.title.as_str());
        assert_eq!(titles, ["Harbour 1", "Harbour 2", "Harbour", "Island", "Island"]);
    }

    #[test]
    fn marketing_labels_are_not_part_of_a_title() {
        let title = "The Quiet Harbour (Bestselling Backlist)";
        assert_eq!(tidy_title(title), "The Quiet Harbour");
    }

    #[test]
    fn shouted_titles_sentence_cased() {
        assert!(is_shouted("ANDHRA MAHABHARATAMU (VOL-1)"));
        assert!(!is_shouted("NATO"));
        assert!(!is_shouted("Telugu Bhārati"));
        assert_eq!(recased("ANDHRA MAHABHARATAMU", "te"), "Andhra mahabharatamu");
        assert_eq!(recased("LA CASA AZUL: TOMO II", "es"), "La casa azul: Tomo II");
        assert_eq!(recased("THE HOUSE OF THE WIND", "en"), "The House of the Wind");
        assert_eq!(recased("NOT ALL WITH A CAT", "en"), "Not All with a Cat");
    }

    #[test]
    fn scan_accession_numbers_stripped_from_titles() {
        assert_eq!(tidy_title("10041 vin'ta padyamulu"), "Vin'ta padyamulu");
        assert_eq!(tidy_title("1984 Nineteen eighty-four"), "1984 Nineteen eighty-four");
        assert_eq!(tidy_title("2001 a space odyssey"), "2001 a space odyssey");
        assert_eq!(tidy_title("101 dalmatians"), "101 dalmatians");
    }

    #[test]
    fn omnibus_titles_kept_whole() {
        for title in ["Valloittava vauva / Neiti Järkevä", "Tiloja / Avaruuksia"] {
            assert_eq!(tidy_title(title), title);
        }
        assert_eq!(
            tidy_title("De engelska språkljuden / av Karl S. Hofsø"),
            "De engelska språkljuden"
        );
    }

    #[test]
    fn slashes_inside_brackets_kept() {
        let title = "A Little Fate (Winter Rose / Witching Hour)";
        assert_eq!(tidy_title(title), title);
    }

    #[test]
    fn cyrillic_languages_told_apart_by_letters_and_words() {
        let detected =
            |text: &str| cyrillic_language(text).map(|language| LANGUAGES[language]);
        assert_eq!(detected("Тіні забутих предків"), Some("uk"));
        assert_eq!(detected("Є люди"), Some("uk"));
        assert_eq!(detected("Българи от старо време"), Some("bg"));
        assert_eq!(detected("Път през годините"), Some("bg"));
        assert_eq!(detected("Човекът, който се смее"), Some("bg"));
        assert_eq!(detected("Тютюн и други разкази"), Some("ru"));
        assert_eq!(detected("Объяснение в любви"), Some("ru"));
        assert_eq!(detected("Подъезд"), Some("ru"));
        assert_eq!(detected("На Дрини ћуприја"), Some("sr"));
        assert_eq!(detected("Проклета авлија"), Some("sr"));
        assert_eq!(detected("Мастер и Маргарита"), Some("ru"));
        assert_eq!(detected("Мёртвые души"), Some("ru"));
        assert_eq!(detected("Бели мугри, ќе дојдат"), None);
        assert_eq!(detected("Шчодры вечар, ўсім"), None);
        let index = |code| Some(crate::language_index(code));
        assert_eq!(detect_language("Тіні забутих предків"), index("uk"));
        assert_eq!(detect_language("На Дрини ћуприја"), index("sr"));
        assert_eq!(detect_language("Ο τελευταίος πειρασμός"), index("el"));
        assert_eq!(detect_language("أولاد حارتنا"), index("ar"));
        assert_eq!(detect_language("بوف کور"), None);
        assert_eq!(detect_language("آگ کا دریا"), None);
        assert_eq!(detect_language("סיפור על אהבה וחושך"), index("he"));
        assert_eq!(detect_language("Na Drini ćuprija"), None);
    }

    #[test]
    fn own_scripts_known_for_the_new_languages() {
        let own =
            |text: &str, code: &str| is_own_script(text, crate::language_index(code));
        let native =
            |text: &str, code: &str| is_native_script(text, crate::language_index(code));
        assert!(
            own("Кобзар", "uk")
                && own("Под игото", "bg")
                && own("На Дрини ћуприја", "sr")
        );
        assert!(own("Ο τελευταίος πειρασμός", "el") && own("أولاد حارتنا", "ar"));
        assert!(own("סיפור על אהבה וחושך", "he"));
        assert!(!own("Kobzar", "uk") && !own("Ho teleutaios peirasmos", "el"));
        assert!(
            !own("Awlād ḥāratinā", "ar") && !own("Кобзар", "el") && !own("Кобзар", "he")
        );
        assert!(!own("Den afrikanske farm", "da"));
        assert!(native("Na Drini ćuprija", "sr") && native("На Дрини ћуприја", "sr"));
        assert!(!native("Кобзар", "ar"));
        for code in ["el", "uk", "bg", "sr", "ar", "he"] {
            assert!(has_own_script(crate::language_index(code)), "{code}");
        }
        assert!(!has_own_script(crate::language_index("hr")));
    }

    #[test]
    fn machine_made_greek_without_accents_recognised() {
        assert!(is_accented_greek("Ο τελευταίος πειρασμός"));
        assert!(is_accented_greek("Ὀδύσσεια"));
        assert!(is_accented_greek("Η ΦΟΝΙΣΣΑ"));
        assert!(is_accented_greek("Το φως"));
        assert!(!is_accented_greek("Ο τελευταιος πειρασμος"));
        assert!(!is_accented_greek("Φ\u{301}ιδια στο σκορπίο"));
        assert!(!is_accented_greek("Ho teleutaios peirasmos"));
    }

    #[test]
    fn registration_groups_and_codes_of_the_new_languages() {
        let language =
            |isbn: &str| isbn_language(isbn).map(|language| LANGUAGES[language]);
        assert_eq!(language("9789600312348"), Some("el"));
        assert_eq!(language("9786181234564"), Some("el"));
        assert_eq!(language("9789660312340"), Some("uk"));
        assert_eq!(language("9786171234567"), Some("uk"));
        assert_eq!(language("9789540901237"), Some("bg"));
        assert_eq!(language("9786191234561"), Some("bg"));
        assert_eq!(language("9789651312342"), Some("he"));
        assert_eq!(language("9788673461236"), None);
        assert_eq!(language("9789770912348"), None);
        assert_eq!(language_bit("scc"), language_bit("srp"));
        assert_ne!(language_bit("srp"), language_bit("hrv"));
        for code in ["gre", "ukr", "bul", "srp", "ara", "heb"] {
            assert!(TARGET_CODES.contains(&code) && language_bit(code) != 0, "{code}");
        }
    }

    #[test]
    fn stop_words_tell_the_new_languages_from_their_neighbours() {
        let foreign = |title: &str, code: &str| {
            is_foreign_title(title, crate::language_index(code))
        };
        assert!(foreign("Война и мир для всех", "uk"));
        assert!(!foreign("Тіні забутих предків та інші твори", "uk"));
        assert!(foreign("The old man and the sea", "el"));
        assert!(!foreign("Ο γέρος και η θάλασσα", "el"));
        assert!(!foreign("Na Drini ćuprija i druge pripovetke", "sr"));
    }

    #[test]
    fn greek_arabic_hebrew_and_ukrainian_tokens_folded() {
        assert_eq!(tokenize("Ο Τελευταίος Πειρασμός"), ["ο", "τελευταιοσ", "πειρασμοσ"]);
        assert_eq!(tokenize("Ὀδύσσεια· ᾠδή"), ["οδυσσεια", "ωδη"]);
        assert_eq!(tokenize("أَوْلَاد حَارَتِنَا"), ["اولاد", "حارتنا"]);
        assert_eq!(tokenize("مدينة مصطفى، إلى"), ["مدينه", "مصطفي", "الي"]);
        assert_eq!(tokenize("كتـــاب"), ["كتاب"]);
        assert_eq!(tokenize("בְּרֵאשִׁית: סיפור"), ["בראשית", "סיפור"]);
        assert_eq!(tokenize("Її Тіні, ґанок"), ["її", "тіні", "ґанок"]);
        assert_eq!(tokenize("На Дрини ћуприја"), ["на", "дрини", "ћуприја"]);
    }

    #[test]
    fn duplicates_sharing_most_isbns_merge_into_the_first() {
        let book = |work, subtitle: &str| Book {
            work,
            subtitle: subtitle.to_string(),
            authors: vec![7],
            ..Book::default()
        };
        let books = [
            book(10, ""),
            book(11, ""),
            book(12, "Wolves of the Calla"),
            book(13, "The Gunslinger"),
            book(14, ""),
            book(15, ""),
        ];
        let entry = |book, title: &str, series_position| Entry {
            book,
            title: title.to_string(),
            series_position,
            ..Entry::default()
        };
        let mut entries = vec![
            entry(0, "L'enfer", 0),
            entry(1, "L' enfer", 0),
            entry(2, "La tour sombre", 0),
            entry(3, "La Tour Sombre", 0),
            entry(4, "Retribution", 2),
            entry(5, "Retribution", 3),
        ];
        let english = 0;
        let isbns = Isbns::from_rows(vec![
            (10, english, 1),
            (10, english, 2),
            (10, english, 3),
            (11, english, 2),
            (11, english, 3),
            (12, english, 4),
            (13, english, 4),
            (14, english, 5),
            (15, english, 5),
        ]);
        let merged = merge_duplicates(&mut entries, &books, &isbns, 0);
        assert_eq!(merged, [(11, 10)]);
        assert_eq!(entries.len(), 5);
        let mut entries = vec![entry(0, "L'enfer", 0), entry(1, "L'enfer", 0)];
        let isbns =
            Isbns::from_rows(vec![(10, english, 1), (10, english, 2), (11, english, 2)]);
        assert!(merge_duplicates(&mut entries, &books, &isbns, 1).is_empty());
        let isbns = Isbns::from_rows(vec![(10, english, 1), (11, english, 2)]);
        assert!(merge_duplicates(&mut entries, &books, &isbns, 0).is_empty());
    }
}
