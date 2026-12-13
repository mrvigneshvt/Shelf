# Contributing

Contributions are welcome: bug reports, translations, catalogue ideas, code. Forking and
shipping your own build is fine too; the MIT license asks only for attribution.

## Setup

| Part | Needs |
|---|---|
| `android/` | JDK 25, Android SDK 37. `./gradlew assembleGithubDebug` |
| `tooling/builder/` | Rust stable. `cargo build --release` |
| `tooling/server/` | Rust stable, `nasm`. `cargo test` |
| `tooling/` | Python 3.11+ |

Open `android/` in Android Studio for the app; the repo root works for everything else.

## Workflow

1. Fork, branch off `master`.
2. Keep the change focused; one topic per pull request.
3. Run `./gradlew lintGithubDebug testGithubDebugUnitTest` in `android/`,
   `cargo fmt --check && cargo clippy && cargo test` in `tooling/builder/`, or
   `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test` in
   `tooling/server/`.
4. Update `README.md` (users) or this file (internals) when behaviour or layout changes.
5. Open the pull request and describe what changed and how you tested it.

## Style

Follow the surrounding code. Self-documenting names, early returns, shallow nesting, no
commentary that the code already states. `ktlint -F "android/app/src/**/*.kt"` for
Kotlin (configured in `.editorconfig`), `cargo fmt` for Rust.

## How it works

```mermaid
flowchart LR
    A[Open Library + national library dumps] -->|monthly| B[Rust builder]
    B -->|GitHub release| C[Catalogue packs]
    C -->|download once| D[Shelf]
    D --> E[Your library stays on device]
```

## Search and sort

**Search**: typo-tolerant, completes words, finds authors and ISBNs. Your own books
show first. Filter by genre or publication year, sort by relevance, popularity or date.

**Library**: search, shelf chips, and a sort and filter sheet (sort, genre, grid or
list). Genres group books automatically, no collections to maintain.

**Tablets**: navigation rail; wide windows (≥ 840 dp) open books in a pane beside the
list, back closes it. Grids and list view add columns with width. Reader text capped at
640 dp per line, extra width → margins. Window narrows → open book moves to full screen.

## Own books

Book missing from the catalogue? Library › **+**, or search it and tap
**Add "…" as own book**. Title, author and shelf stay on device. Cover drawn on device,
or tap it, in the sheet or on the book page, to pick your own image.
Library › file icon imports a book file instead (see [Formats](#formats)). Same file
twice → same book. Imported files and own covers move along on device transfer; cloud
backup keeps the library only, so re-import files there.

## Formats

Detected by content (magic bytes), extension only as fallback: a CBR that is really a ZIP
still opens. Title and author read on import where the format has them. Without a table
of contents, chapters start at `h1`–`h3` headings or a short centered first line. Same
file under another extension → same book, progress kept.

<table>
<tr><th width="1%">Kind</th><th width="1%">Extensions</th><th width="1%">Reads</th></tr>
<tr><td>EPUB</td><td><code>epub</code> <code>kepub</code></td><td>spine, nav/NCX chapters (also <code>#anchors</code> inside one file), images, styles</td></tr>
<tr><td>Kindle</td><td><code>mobi</code> <code>azw</code> <code>azw3</code> <code>kf8</code> <code>prc</code></td><td>MOBI 6 and KF8 (also joint files), PalmDOC and HUFF/CDIC, images, EXTH metadata; DRM refused. Chapters: MOBI 6 guide TOC, else page breaks</td></tr>
<tr><td>Palm</td><td><code>pdb</code></td><td>PalmDOC text or HTML, MOBI</td></tr>
<tr><td>FictionBook</td><td><code>fb2</code> <code>fbz</code> <code>fb2.zip</code></td><td>sections, styles, embedded images</td></tr>
<tr><td>PDF</td><td><code>pdf</code></td><td>pages via <code>PdfRenderer</code></td></tr>
<tr><td>Comics</td><td><code>cbz</code> <code>cbr</code> <code>cb7</code> <code>cbt</code></td><td>image pages, natural order; CBR only as ZIP</td></tr>
<tr><td>Office</td><td><code>docx</code> <code>odt</code> <code>rtf</code></td><td>headings (any Word language), bold/italic (DOCX), images (DOCX, ODT); comments skipped</td></tr>
<tr><td>Web, text</td><td><code>html</code> <code>htm</code> <code>xhtml</code> <code>htmlz</code> <code>txt</code> <code>txtz</code> <code>md</code></td><td>headings, styles; UTF-8 or Windows-1252</td></tr>
</table>

A plain `zip` opens as whatever it holds: EPUB, DOCX, ODT, FB2, HTML, images or text.
ZIP, 7z and tar via `java.util.zip` and
[Commons Compress](https://commons.apache.org/proper/commons-compress/); 7z and tar pages
unpack to the cache while open (2 GB cap), cleared on start. Kindle reader in
`data/Mobi.kt`, everything else in `data/Documents.kt`. Long scans use one `Matcher`
(`Regex.scan`): `findAll` re-copies the input per match on Android.

## Free books

Settings › **Free books**: one switch per source, all off by default. Book page › cloud
icon (online, no file yet) → sheet. Only switched-on sources serving the catalogue
language are contacted, in parallel. Per source: up to 8 title/author matches → their
`steps` (file, size, cover) → up to 5 offers. Tap one → file saved like an import,
reader opens. Failed or cancelled → nothing kept, tap to retry.

### Sources

Every source is a JSON recipe: data only, nothing executed. Built-ins ship in
[`assets/sources/`](../android/app/src/main/assets/sources) (file name = id) and serve as examples:
[Standard Ebooks](../android/app/src/main/assets/sources/standard-ebooks.json) (Atom feed),
[Project Gutenberg](../android/app/src/main/assets/sources/gutenberg.json) (OPDS + step),
[Wikisource](../android/app/src/main/assets/sources/wikisource.json) (JSON API, `skip`),
[Internet Archive](../android/app/src/main/assets/sources/internet-archive.json) (Lucene query, regex over JSON).

Own sources: Settings › Free books › **Own sources**. Create in form or file, import or
export `shelf-sources.json` (device only, not backed up). **Test** traces each request.

| Key | Meaning |
|---|---|
| `name`, `about` | settings row; `about` = language → text |
| `search` | `url`, optional `body` (POST), `items` rule, `fields` (`title` required) |
| `steps` | extra requests per candidate; each adds its `fields` |
| `download`, `cover` | file URL, optional cover URL |
| `format`, `languages` | `epub` default; empty `languages` = all |
| `headers` | sent only to the search host |

Rules: `css` → `json` (dot path) → `attr` → `regex` (first group); `<?xml` pages parse as
XML. Fields `size`, `format` describe the file, `skip` drops the item. `{name}` inserts
URL-encoded, `{+name}` raw. Variables: `{query}`, `{title}`, `{author}`,
`{titleWords}`, `{surname}`, `{language}`, `{language3}` (`ger`), `{languageName}`
(`German`), `{isbn}`, `{isbns}`, plus every field. Limits: https only, pages 5 MB,
files 200 MB, regex 2 s.

## Scan a cover

Search › scan icon (hidden without camera). Hold a cover in view: frames are matched
live against the **selected catalogue**; clear leader → vibration, frozen frame with
dots on the read title, sheet with book, shelf picker, **Scan again**. Tap → capture
with a lower threshold. ISBN barcodes (EAN-13, QR) are read with ZXing and looked up in
every installed catalogue.

On device, pure Kotlin, no network; camera via CameraX:

- `data/Lines.kt`: 1280×960 grayscale, deskew and line finding at ≤ 640 px, 48 px crops
  from the full frame
- `data/Recognizer.kt`: CNN for `assets/scan.bin` (PP-OCRv6 tiny, Apache-2.0,
  300 Latin characters, 1.2 MB), warmed up on open
- `data/Scan.kt`: orientation probed once and kept, top 8 lines read in parallel,
  typo-tolerant title/author matching; generic titles need the author, series names
  count half; stop rule over decaying scores

`scan.bin`: `SCAN`, version 3, line height, alphabet, layers (grouped/strided conv,
8/16-bit weights, squeeze-excite, pool). Built from source, byte for byte:

```sh
apt install python3-onnx python3-yaml python3-numpy   # or pip install onnx pyyaml numpy
python3 tooling/scan.py [out]                         # default: assets/scan.bin
```

`tooling/scan.py` downloads `PaddlePaddle/PP-OCRv6_tiny_rec_onnx` at a pinned Hugging
Face commit, checks SHA-256, folds batch norm, keeps Latin characters, quantizes to
16 bit. Math in float64 → same bytes across numpy/BLAS versions. CI `scan` job
rebuilds it on Debian trixie and fails on any diff. F-Droid recipe: `rm` the asset,
`sudo` installs the three packages, `build: python3 ../../tooling/scan.py`.
Bench data and training: gitignored `scanbench/`; `./gradlew scanBench` simulates
real-time scanning (`--tune`, `--rematch` rescores stored lines without OCR).

## Catalogue

<table>
<tr><th width="1%">Type</th><th width="1%">Contents</th></tr>
<tr><td>Languages</td><td>English · Deutsch · Français · Español · Eesti · Svenska · Polski · Čeština · 한국어 · Suomi · 日本語 · Latviešu · Português · Русский · Italiano · 中文 · Nederlands · Dansk · Norsk · Magyar · Română · Türkçe · Hrvatski · Català · Ελληνικά · Українська · Български · Српски · العربية · עברית · తెలుగు · हिन्दी</td></tr>
<tr><td>Genre packs</td><td>fantasy · scifi · mystery · romance</td></tr>
<tr><td>More packs</td><td>kids · young-adult · nonfiction · general</td></tr>
</table>

English `core` and `ranks` ship in the APK (`bundledLanguage`). Other languages and
packs download on demand, verified by SHA-256; onboarding requires the chosen
language's `core` unless it is installed. Language pickers (app and catalogue) show
native names as chips: English, Deutsch, Français, Español plus the chosen and installed
ones; **Show all** reveals the rest. ✓ marks the chosen one, a download mark installed
catalogues. Catalogue language ≠ app language: `LANGUAGES` (catalogues) extends
`APP_LANGUAGES` (Weblate strings) in `Packs.kt`; `APP_LOCALES` adds regional variants
(`pt-PT`, `values-pt-rPT` overrides only differing strings over `values-pt`, Brazilian).
Other regions (en-GB, de-AT, fr-CA, es-MX, …) fall back to the base language. Builder
`LANGUAGES` already has pt, ru, it; move them into the app's `LANGUAGES` once a catalogue
release contains their packs.
Packs include ISBNs of editions in their language; older apps ignore them.

<table>
<tr><th width="1%">Source</th><th width="1%">Use</th><th width="1%">Licence</th></tr>
<tr><td><a href="https://openlibrary.org/developers/dumps">Open Library</a></td><td>works, editions, readers, covers</td><td>CC0</td></tr>
<tr><td><a href="https://data.dnb.de/opendata/">DNB</a> title dump</td><td>German editions, series, volumes, ISBNs, audience, publishers, credits</td><td>CC0</td></tr>
<tr><td><a href="https://data.digar.ee/">ERB</a> Estonian books</td><td>Estonian editions, series, volumes, ISBNs, genres, DIGAR covers</td><td><a href="https://doi.org/10.5281/zenodo.8228805">CC0</a></td></tr>
<tr><td><a href="https://www.bnf.fr/fr/les-donnees-de-la-bnf">BnF</a> Bibliographie nationale</td><td>French editions, series, volumes, ISBNs, audience</td><td>Licence Ouverte</td></tr>
<tr><td><a href="https://libris.kb.se/">LIBRIS</a> instances + persons</td><td>Swedish editions, series, ISBNs, genres, authors, publishers, credits</td><td>CC0</td></tr>
<tr><td><a href="https://data.bn.org.pl/">BN</a> books, e-books</td><td>Polish editions, series, volumes, ISBNs, genres</td><td>CC0</td></tr>
<tr><td><a href="https://aleph.nkp.cz/data/">NKP</a> national catalogue</td><td>Czech editions, series, volumes, ISBNs, genres</td><td>CC0</td></tr>
<tr><td><a href="https://lod.nl.go.kr/">NLK</a> LOD books</td><td>Korean editions, series, ISBNs, KDC forms, publishers, credits</td><td>KOGL type 1</td></tr>
<tr><td><a href="https://data.nationallibrary.fi/">Fennica</a></td><td>Finnish editions, series, volumes, ISBNs, genres</td><td>CC0</td></tr>
<tr><td><a href="https://bl.iro.bl.uk/server/api/core/items/d194ffaf-4d53-4313-b6f2-25a97f92e99f">BNB</a> linked data (2018)</td><td>English series, titles, publishers and credits for Open Library works</td><td>CC0</td></tr>
<tr><td><a href="https://www.bne.es/es/catalogos/datos-enlazados">BNE</a> MARC21 + persona authorities</td><td>Spanish editions, series, volumes, ISBNs, genres, translators, VIAF/ISNI/Wikidata authors</td><td>CC0</td></tr>
<tr><td><a href="https://support.nii.ac.jp/en/cinii/api/api_outline">CiNii Books</a> (NACSIS-CAT)</td><td>Japanese editions (NCID), ISBNs, series, translators</td><td>CC BY 4.0, NII</td></tr>
<tr><td><a href="https://dati.lnb.lv/en/dataset/retrospective_bibliography">LNB</a> retrospective bibliography (1525–, yearly)</td><td>Latvian and Russian editions, ISBNs, genres, original language</td><td>CC0</td></tr>
<tr><td><a href="https://opendata.bnportugal.gov.pt/eng_index.htm">BNP</a> catalogue (UNIMARC MarcXchange)</td><td>Portuguese editions, series, ISBNs, UDC forms, audience</td><td>CC0</td></tr>
<tr><td><a href="https://www.loc.gov/cds/products/MDSConnect-books_all.html">Library of Congress</a> Books All 2016</td><td>Portuguese, Russian, Italian, Hindi, Chinese, Danish, Norwegian, Hungarian, Romanian, Turkish, Croatian, Catalan, Greek, Ukrainian, Bulgarian, Serbian, Arabic and Hebrew editions, ISBNs, series, genres</td><td>public domain</td></tr>
<tr><td><a href="https://www.bib-bvb.de/web/b3kat/open-data">B3Kat</a> union catalogue (BVB, KOBV; MARCXML)</td><td>Italian, Danish, Norwegian, Hungarian, Romanian, Turkish, Croatian, Catalan, Greek, Ukrainian, Bulgarian, Serbian, Arabic and Hebrew editions, ISBNs, series, genres</td><td>CC0</td></tr>
<tr><td><a href="https://wiki.k10plus.de/display/K10PLUS/Open+Data">K10plus</a> union catalogue (GBV, SWB; MARCXML)</td><td>Italian, Danish, Norwegian, Hungarian, Romanian, Turkish, Croatian, Catalan, Greek, Ukrainian, Bulgarian, Serbian, Arabic and Hebrew editions, ISBNs, series, BK classes</td><td>CC0</td></tr>
<tr><td><a href="https://library.harvard.edu/services-tools/harvard-library-apis-datasets">Harvard Library</a> bibliographic dataset (MARCXML)</td><td>the shared languages above, editions, ISBNs, original titles (240 <code>$l</code>), series</td><td>CC0</td></tr>
<tr><td><a href="https://lito.cul.columbia.edu/extracts/ColumbiaLibraryCatalog/">Columbia University Libraries</a> catalogue extracts (MARCXML)</td><td>the shared languages above, editions, ISBNs, original titles (240 <code>$l</code>), series</td><td>CC0</td></tr>
<tr><td><a href="https://ndlsearch.ndl.go.jp/help/api/specifications">NDL</a> full OAI-PMH dump (DC-NDL), filtered once by <code>tooling/ndl.py</code></td><td>Japanese literature (NDC 9xx, 726.1 comics, 726.6 picture books) with ISBN, series, volumes, translators, original titles and languages</td><td>NDL Public Data License 1.0</td></tr>
<tr><td><a href="https://opendata.swiss/en/dataset/swiss-book-2001">Swiss Book</a> (Swiss National Library, OAI-PMH MARC21, harvested by <code>tooling/oai.py</code>)</td><td>German, French and Italian editions published in Switzerland, ISBNs, series, GND genres</td><td>open, no restrictions</td></tr>
<tr><td><a href="http://client.asp.hunteka.hu/mnm-oai/repositories/mnmkvt-bib?verb=Identify">Hungarian National Museum library</a> (OAI-PMH MARC21, <code>tooling/oai.py</code>)</td><td>the few Hungarian literary books of a history library (008/33 only)</td><td>CC0</td></tr>
<tr><td><a href="https://data.norge.no/en/datasets/d1da7028-d509-3478-86ad-ea65b2089993">Norwegian national bibliography</a> (National Library of Norway via Sikt Bibsys, OAI-PMH MARC21 set <code>norbok</code>, <code>tooling/oai.py</code>)</td><td>Norwegian (Bokmål, Nynorsk) editions, ISBNs, series, ntsf genres, original titles</td><td>NLOD 2.0, Nasjonalbiblioteket</td></tr>
<tr><td><a href="https://labs.onb.ac.at/en/dataset/catalogue/">ÖNB</a> catalogue (Austrian National Library, OAI-PMH MARC21 set <code>FULLMARC</code>, <code>tooling/oai.py</code>)</td><td>German editions held in Austria, ISBNs, series, GND genres</td><td>CC0, ÖNB Labs</td></tr>
<tr><td><a href="https://data.gov.lt/datasets/2625/">LIBIS bibliographic records</a> (National Library of Lithuania, data.gov.lt JSON API, UDC 821 and 929 books paged once by <code>tooling/lnb.py</code>)</td><td>Lithuanian and Russian printed literature with ISBNs, series, UDC forms, audience</td><td>CC BY-NC 4.0, LNB</td></tr>
<tr><td><a href="https://www.donneesquebec.ca/recherche/dataset/documents_publies_quebec">BAnQ Documents publiés au Québec</a> (CSV, Windows-1252)</td><td>French editions from Quebec legal deposit, ISBNs, genres, Dewey labels</td><td>CC BY 4.0</td></tr>
<tr><td><a href="https://data.bibliotheken.nl/id/dataset/nbt">KB NBT</a> Nederlandse Bibliografie Totaal</td><td>Dutch editions, series, volumes, ISBNs, genres, original titles, publishers, translators</td><td>ODC-By 1.0, KB</td></tr>
<tr><td><a href="https://www.wikidata.org">Wikidata</a> via <a href="https://qlever.dev">QLever</a></td><td>work Q ids, labels, original language, publication year (also of works only linked by their author and title), main subjects and genres (themes), series names per language and volume numbers, OL ids, author GND/VIAF/ISNI (sidecars, author guard)</td><td>CC0</td></tr>
<tr><td><a href="https://www.gutenberg.org/ebooks/offline_catalogs.html">Project Gutenberg</a> RDF</td><td><code>pg:</code> ids, summaries (sidecars)</td><td>public domain</td></tr>
</table>

One library per catalogue: DNB → de, ERB → et, BnF → fr, LIBRIS → sv, BN → pl, NKP → cs,
NLK → ko, Fennica → fi, BNB → en (joins only, adds no works), BNE → es, CiNii and NDL → ja,
Swiss Book → de, fr, it (`swiss_de`, `swiss_fr`, `swiss_it`, same file filtered by 008/35),
HNM → hu, NB (Norwegian national bibliography) → no, ÖNB → de, LIBIS → lt (`lnb_lt`) and ru (`lnb_lt_ru`, same file), BAnQ → fr, LNB →
lv (`lnb_lv`) and ru (`lnb_ru`, same files, 008 `rus`), BNP → pt, Library of Congress →
pt, ru, it, hi, zh (`loc_pt`/`loc_ru`/`loc_it`/`loc_hi`/`loc_zh`, same 43 files filtered by
008/35; `loc_zh` reads vernacular 880 fields and counts LC classes PL2250–3299 and PZ as
literature), NCL Taiwan new-title notices → zh (`tooling/ncl.py`, monthly CSVs since 2024
as JSONL; literature subjects or novel, comic and children's shelves), KB NBT → nl (`nbt`,
TriG dump; schema.org books in `nl` with ISBN). NBT genres are forms, not subgenres:
31 literary Brinkman genre ids (`NBT_GENRES`: novels, poems, plays, youth stories,
picture books, comics, fairy tales, humour) add works, other Dutch records only join.
Shared sources feed several catalogues, the record's 008/35 picks one: B3Kat (`b3kat`),
K10plus (`k10plus`), Harvard (`harvard`), Columbia (`columbia`) and the Library of
Congress (`loc`) → da, no (`nor`, `nob`, `nno`),
hu, ro, tr, hr (`hrv`, `scr`), ca, el (`gre`), uk, bg, sr (`srp`, `scc`), ar, he
(`SHARED_LANGUAGES`); none has a national dump here. B3Kat and K10plus feed it too (three
times the literary works of `loc_it` alone); `loc` leaves Italian to `loc_it`.
`builder union <dir> <union>=<dump>...` filters the union dumps (`UNIONS` in
`src/union.rs`; B3Kat and K10plus by their 003 agency, Harvard and Columbia whole), 110
B3Kat and K10plus files (56 GB, 100 M
records) once into `<dir>/<source>-<language>.xml.gz`: monographs (leader `am`) with an
ISBN in a shared language, 1.65 M records in 28 extracts, 3.5 min on 14 cores. One part
per dump file under `<dir>/parts`, written to `.tmp` and renamed, skipped while newer than
its dump; extracts are rebuilt from the parts in file name order, so a rerun gives the
same bytes. Parts hold only the languages of the run that wrote them: delete
`<dir>/parts` after changing `SHARED_LANGUAGES`.
Union records are literary with a stated 655 form (`Fiktionale Darstellung`,
`Erzählende Literatur`, `Theaterstück`, comic, picture, children's and youth book), BK
class 17.97/17.98 (texts of one author, collections) or a 245 `$b` naming a form in its
first two words (`roman`, `regény`, `noveller`, `versek`, …); scholarly forms
(`Hochschulschrift`, `Aufsatzsammlung`, `Biografie`, …) win. Machine-assigned 655 terms
(`$8` → 883) are ignored on records with a 600 person subject: books about an author.
Other union records only join (most K10plus records carry no form at all); DDC, RVK and
LC classes are not used, they mark criticism as often as literature. Titles lose
non-sort marks (`¬`, `<…>`, U+0098/9C), `[u.a.]` and what follows ` : ` or ` = `.
Languages with their own script (el, uk, bg, ar, he, and Russian from the Library of
Congress) are never shown romanised (`shared_record`): the title comes from the 880
field linked by `$6`, records without one are dropped. Only Library of Congress
romanisation of Russian, Ukrainian and Bulgarian is turned back (`cyrillic.rs`): on
records carrying both forms it gives the 880 title for 98.0 % (ru, 53,244 titles), 98.2 %
(uk, 3,523) and 98.1 % (bg, 5,339); most misses are 880 typos (`XВIII`, `Iстория`), the
rest foreign words and pre-1918 spelling, which is not reversed (final `ъ` is not
romanised); a word with a letter outside the scheme drops the record. Russian headings
are turned back only when spelled in the scheme (`Tolstoy, Leo` stays). Open Library
editions in these languages are turned back only when a letter of the scheme (`ĭ`, `ʹ`,
tie bars) shows it. The German scheme of B3Kat and K10plus reaches 96 % and
92–94 % (two schemes mixed, typing errors), Greek loses its accents, Arabic and Hebrew
their vowels: 880 only. To measure again: `SHELF_SCRIPT_PAIRS=<tsv> cargo test reversal`
(rows: MARC language, source, field, record, romanised, original). Greek 880 titles
without accents are machine-made and dropped (`is_accented_greek`). Author names follow
the title: original script, else reversed (LoC), else none; translations keep the
author as catalogued. Latin letters typed into Cyrillic words (`Панiка`) become Cyrillic.
Serbian is printed in both scripts: Latin stays, Cyrillic comes from 880. Tamil, Kannada
and Malayalam are not fed: 1,533 original-script titles in all three sources, most of
them machine-transliterated.
Persons and genre labels live outside the NBT graph: authors come from inline person
nodes, else the statement of responsibility (`vert. door` → translator); original titles
from `translationOfWork`, series from `isPartOf` book series records. Russian,
Italian and Brazilian books have no open national dump (RSL, NLR, SBN, FBN). CiNii has no genre: Japanese records (kana in title or publisher) with ISBN
join; only titles or series naming a literary form (小説, 文庫, 童話, 詩集, …) add works.
Join Open Library works by ISBN, else title or original title + author; per language, so
editions never cross catalogues. Missing works get stable ids `1,000,000,000 + base +
local id` (`ID_RANGES`, test asserts no overlap and < 2³¹); later Open Library match →
alias. Rank below Open Library books with readers. Ranges based at 2³¹ and above are
extended: their works are `500,000,000 + (base + local id − 2³¹)`, between Open Library
ids and 10⁹ (`synthetic`, `is_open_library`). The catalogue format stays 2; apps before
extended ids treat them as Open Library ids only for cover and photo URLs, and never
install the languages that use them.

| Library | Base | Size | Local id |
|---|---|---|---|
| DNB | 0 | 200 M | record number |
| LIBRIS, BN, NKP, NLK, Fennica, BnF | 200 M … 700 M | 100 M each | number or hash |
| BNB | 800 M | 10 M | never emitted (joins only) |
| Harvard | 810 M | 20 M | language slot (0.5 M) + record id hash |
| Columbia | 830 M | 15 M | language slot (0.375 M) + record id hash |
| NDL | 845 M | 30 M | NDL bib id |
| Swiss Book de, fr, it | 875 M, 879 M, 883 M | 4 M, 4 M, 2 M | MMS id hash |
| HNM | 885 M | 1 M | `MNMKVT` number hash |
| BAnQ | 886 M | 5 M | ISBN hash (one CSV row per record and ISBN) |
| NB Norway | 891 M | 9 M | MMS id hash |
| BNE | 900 M | 100 M | Alma MMS sequence (`99` + n + check + `8606`) − 10⁹ |
| ERB | 1,000 M | 20 M | `b` number |
| CiNii | 1,020 M | 27 M | NCID prefix slot + 7 digits (`NCID_RANGES`, 12.8 M NCIDs) |
| LNB Latvia | 1,047 M | 10 M | `LNC04`/`NBA02` slot + number |
| BNP Portugal | 1,057 M | 10 M | record number |
| LNB Russian | 1,067 M | 10 M | `LNC04`/`NBA02` slot + number |
| LoC ru, it, pt | 1,077 M, 1,107 M, 1,127 M | 30 M, 20 M, 20 M | LCCN hash |
| LoC hi | 1,147 M | 0.48 M | LCCN hash |
| LoC zh (extended) | 2³¹ | 100 M | LCCN hash |
| NCL Taiwan (extended) | 2³¹ + 100 M | 100 M | ISBN hash |
| KB NBT (extended) | 2³¹ + 200 M | 100 M | PPN without check character |
| B3Kat (extended) | 2³¹ + 300 M | 100 M | `BV` number |
| K10plus (extended) | 2³¹ + 400 M | 40 M | language slot (1 M) + PPN hash |
| LoC shared (extended) | 2³¹ + 440 M | 10 M | language slot (0.25 M) + LCCN hash |
| ÖNB (extended) | 2³¹ + 480 M | 10 M | MMS id hash |
| LIBIS lt, ru (extended) | 2³¹ + 490 M, 2³¹ + 495 M | 5 M each | record code hash |

Free: 891 M … 900 M below 2³¹ − 10⁹; extended ranges have 50 M left below 10⁹ (2³¹ + 450 M …). Slotted ranges give each of up to 40 languages its own share (`slot_id`), so one hashed id never names works in two catalogues. Hashed ids that collide are probed to the next free id in the
range (sorted by record id, so stable).

Join guards (`libraries.rs`, named constants):

- Compilations never join by title: ISBD `A ; B`, `A / B`, MARC 245 `$a` ending in `;`,
  and `A and B` (`y`, `und`, `et`, …) when both halves are titles of the same writer on
  ≥ 3 records. Open Library titles with ` ; ` or ` / ` never claim by title.
- Rare subtitles never split: `Title: subtitle` on < 2 records also keys on `Title`.
- Original titles join only when the main title is rare (< 3 records) or the same
  title → original pair is on ≥ 2 records.
- Authority ids beat names: two records with different first-author authorities (GND,
  BNE persona → VIAF/ISNI/Wikidata, MARC `100 $0`) never join by title; an Open Library
  author whose Wikidata GND/VIAF/ISNI differ from the record's never claims it.
- Weak Open Library authors (no birth year, no Wikidata link) claim by title only when
  the library record carries the same full name (all name words co-occur), not just
  surname + initial. Joined works keep Open Library title unless every
local Open Library edition title is foreign, take library series. Series with ≥ 3
writers whose titles don't name it are publisher series and dropped. Genre-only pulp
issues (`Dr. Norden 631 - Arztroman`) skipped.

MARC libraries (ERB, BN, NKP, Fennica, BNE, LNB, Library of Congress, B3Kat, K10plus;
`marc.rs`, binary
or XML):
language from 008/35,
literature from 008/33 fiction form, UDC `821`, YKL 80–85 or a literary 655/380 genre;
textbook, activity, colouring, song books skipped; 008/22 audience; genres → tags;
245 `$n`/`$p`, 490/830 → series (`/ author` cut); volumes over 40 keep `Title N` without
series; 240 or 246 (translations) → original title; 041 `$h` or UDC `821.xxx` → original
language; 700 translator roles, 264/260 `$b` publisher, 520 description, 100 `$0` authority.
BNE persona file: name + birth year → VIAF/ISNI/Wikidata (name/title authorities skipped,
ambiguous names dropped). BNP reuses the UNIMARC parser (101 `por`, MarcXchange XML,
UDC 675 `821…-31/-32/-1/-2/-93` → fiction, stories, poetry, drama, kids). BnF UNIMARC: 101 `fre`, 105/11
literature code, 100/17 audience, 686 class (803 novels, 801 poetry, 802 drama, 805
comics, 809 children), 200 `$h`/`$i` volumes, 225/461 series, 454 original.
LIBRIS (`linked.rs`): Swedish instances with literary genre/form term or SAB `H`
class; authors inline, from the persons dump, else statement of responsibility.
NLK: Korean books with KDC 8x1–8x3 or literary keyword; `(…)` title prefixes dropped.
In he, ar, el, uk, bg, ru, ja, ko, zh, hi and te an Open Library title without the
language's own script never replaces one in it, and a Wikidata label in that script wins.

Titles drop series/volume prefixes (`Gregs Tagebuch 01 . Von Idioten umzingelt!` →
`Von Idioten umzingelt!`, `Band 2: Orwood` → `Orwood`), edition tags, `. Roman.`,
trailing dots. Prefix naming writer's series → joins it. Series names searchable. Same
title + writer (surname, first initial) → one book.

Cleaning (all sources): control/zero-width chars, mojibake, entities fixed; MARC
`/ responsibility`, store suffixes, `(Series #2)` tails dropped (tail → series); junk and
low-content titles rejected. Authors normalized (`Last, First`, roles, dates, caps);
same-name Open Library authors merged, also an undated record with its only dated namesake and
records sharing a Wikidata id, if the names agree (`names_agree`). Kids pack skips horror/thriller unless
picture-book/middle-grade.

Descriptions (works scoring ≥ `DESCRIPTION_MIN_SCORE` in the catalogue language), native
first: Open Library text in that language → longest edition text in it (works with ≥ 3
readers) → best library text in that language (MARC 520,
UNIMARC 330, Libris, CiNii; every record scored: length, names the title,
≥ 3 ` -- `/` ; ` contents separators −600, cut mid-sentence −700; language detected from
the text, else the record's) → Gutenberg summary (English) → NLLB translation of the Open
Library text. Works with native text request no translation.

Covers: Open Library → DNB (ISBN), DIGAR thumbnail (ERB 856 `nlib-digar` id), Bookbites
(LIBRIS, ISBN) or Open Library by ISBN (other libraries), view time only → drawn. Wide
jacket scans show front half. Author photos from Open Library follow **Online covers**.

Search folds Latin accents (Polish, Czech, Latvian, Danish `æ ø`, Hungarian `ő ű`,
Romanian `ș ț`, Turkish `ş ğ ı İ`, Croatian `đ` too), lowercases Cyrillic (ё → е),
maps full-width ASCII, strips Greek accents (`ς` → `σ`), Arabic and Hebrew vowel marks
and tatweel, folds Arabic `أ إ آ` → `ا`, `ى` → `ي`, `ة` → `ه`, keeps Hangul syllables,
Telugu and Devanagari letters and splits kana/Han runs (Japanese and Chinese) into overlapping bigrams
(`ノルウェイの森` → `ノル ルウ ウェ ェイ イの の森`, `・` breaks runs); builder and app
tokenize alike (`catalog.rs` / `Search.kt`, same test strings).

Sidecars (server only, not in `manifest.segments`, `sidecar.rs`): `links.bin` (`SHLK`),
`extras.bin` (`SHEX`) and `people.bin` (`SHPE`, keyed by author number), merged from
per-language files. Layout: magic,
version 2, section table, `meta`, one section per language = block index (count, first work
per block, offsets) over raw deflate blocks of 16 records sorted by work (varint delta,
varint length, record; texts length + UTF-8, lists count + items).

| File | Per work |
|---|---|
| `links` | Wikidata Q, OL work ids (with aliases), `pg` ids, original title key, original language, first-author authorities (`gnd:` `viaf:` `wikidata:` `ol:` `isni:` `lc:` `bne:`) + name key, series key + position, record count, majority language (empty = unknown), original-title votes (key + records, most first), compilation (most records or ` ; `/` / ` title) |
| `extras` | best description per language (OL, library 520/330, Gutenberg summary, NLLB), identifiers, Wikidata labels, translators, original title, editions (year, publisher, ISBN, format, record id; ≤ 300), contributors (role + name, ≤ 8; trailing, older files lack it) |
| `people` | per credited author: death year, bio (Markdown and source lines cut, ≤ 1,200 chars), other names (≤ 6), authority ids (OL `remote_ids`, Wikidata, first-author library authorities) |

Contributor roles (`people.rs`): translator, illustrator, editor, narrator from MARC
700/702 `$e`/`$4` (codes and terms in every catalogue language, UNIMARC `730`/`440`/`340`)
and Open Library edition `contributors` / `contributions` (`Name (Role)`); names
deduplicated ignoring case. Translators, contributors and library editions are kept per
record (or edition) language: each catalogue's extras hold only its own.

Works layer (`works.bin`, `SHWK`, server only, release asset outside the manifest): one
book across all catalogues, built in the `pool` stage of `builder run` from the release's
segments (each pack's current chain + newest ranks, ALIA renames applied), manifest and
`links`. No global union-find (it chains translations into garbage): a unified work
holds **≤ 1 work per language**, every merge checks it, `unify` asserts it (job fails).
Within-language dedupe stays in the per-language builds.

1. Same work id in several catalogues → one work (ids are global: OL ids, library ranges).
2. Open Library works merge only when Wikidata names both (same Q, no member with another
   Q), or by translation vote: the smaller work (fewer records) votes, ≥ 2 records and
   ≥ 60 % of its original-title votes name a title key of the other, both majority
   languages known and different, same author, no compilation, no Wikidata conflict.
3. Library-only works (≥ 1,000,000,000) attach to one unified work with an OL member on
   strong evidence: same Wikidata Q; original title key (≥ 60 % of its votes, else the
   links key) + shared author authority id + different language; author + series key +
   position + different language. Library-only works with the same Q join each other.
4. Series alignment: numbered volumes per (language, series key, first-author name key),
   from the segments, so catalogues without `links` take part. Two series of one author
   in different languages align when a unified work holds a volume of each at the same
   position and none at different positions, and each has only that partner in the other
   language; their other volumes join position by position (translated series names).
   Up to 3 rounds, new joins give new anchors; each pair proposed once. Every phase counts
   proposals from one cluster once (its members in several languages proposing the same
   target are not a language conflict).
5. Refused, works stay apart: a work with evidence for two unified works, two works of one
   language claiming one unified work (or its language is taken), Wikidata disagreeing.

Author aliases: author numbers credited under one name key in one unified work are one
person (twin Open Library records, library ids); canonical number = smallest OL id, else
smallest; groups over 8 numbers stay apart.

Named constants (`VOTE_RECORDS`, `VOTE_SHARE`), data shape only, never titles or authors.
Unified id: smallest OL id of the members, else the oldest synthetic id (previous unified
id, then previous member, then smallest). Changed ids → alias old → new (previous aliases
carried), so old URLs redirect. Layout (little endian): magic, u32 version 1, u8 language
count + (u8 length, code), u32 count + per multi-language work (ascending) u32 unified id,
u8 members + (u8 language index, u32 local id), u32 alias count + (u32 old, u32 new).
Version 2 appends u32 count + (u32 alias, u32 author) pairs; version 1 still reads. Works
in one catalogue only are left out (unified id = local id).

The builder crate is a library (`src/lib.rs`: every module, `LANGUAGES`) plus a thin CLI
(`src/main.rs`: build orchestration; `run.rs`: the stages of a release; `qa.rs`). The server does
not use it, only the database that `books.rs` writes (see "Website database"). `reader.rs`
reads SHLF v2 like `Segment.kt`/`Catalogue.kt` (records, terms, ranks, ISBNs, covers,
descriptions, completions, tombstones, chains like `Packs.kt`), `search.rs` holds the
shared tokenizer, ranks like `Search.kt` and `search_all` (every catalogue in parallel,
merged by unified id, best score, best scoring book first; used by `qa`),
`works.rs` reads/writes `works.bin`, `sidecar.rs` reads and writes the sidecars.

Local check (2026-10-31 Open Library and library dumps; works = placed in packs):

| Language | Before | After | Library adds (unique works) | OL works enriched |
|---|---|---|---|---|
| es | 132,730 | 418,934 | BNE 264,392 | 58,838 |
| ja | – | 157,253 | CiNii 147,593 | 5,637 |
| lv | – | 7,347 | LNB 6,014 | 821 |
| fr | 659,383 | 660,030 | BnF 515,758 (510,219) | 74,669 (75,649) |
| et | 41,539 | 41,603 | ERB 32,017 (31,662) | 10,584 (10,693) |
| ko | 187,285 | 187,865 | NLK 186,133 (185,543) | 431 (439) |
| fi | 105,233 | 105,298 | Fennica 85,262 (84,647) | 18,899 (19,118) |

Brackets: before the guards. Wikidata links 87,983 OL works and 293,514 authors;
Gutenberg matches ≈ 2,000 works.

## Website database

`books.bin` holds every catalogue in one file made for lookups: nothing has to be unpacked
or built in memory, so a program can map it and answer a search in well under a
millisecond. `builder web` writes it (`src/books.rs`), the server reads it
through `packages/rust/src/offline/books.rs` of
[bookinfo](https://github.com/tn3w/bookinfo). It is open data like the rest of a release:

```sh
base=https://dl.shlf.bid/catalogue-2026-12-12
curl "$base/books.json?$(date +%s)" -o books.json
version=$(jq -r .sha256 books.json)
jq -r '.parts[]' books.json | xargs -P 8 -I{} curl -s "$base/{}?$version" -o {}
cat $(jq -r '.parts[]' books.json) | sha256sum
```

A release can be built again under the same name. The part after `?` keeps caches from
answering with files of the build before. The Rust crate
[bookinfo](https://github.com/tn3w/bookinfo/tree/main/packages/rust#offline) does all this.

**Parts.** The file comes as `books.bin.000`, `books.bin.001`, … of 25 MiB, the most
Cloudflare Pages takes. `books.json` is written and uploaded last: `format` (3), `release`,
`size` and `sha256` of the whole file, and `parts` in order. The parts are simply cut, so
`cat books.bin.* > books.bin` gives the whole. Their size is a multiple of the memory page,
so they can also be mapped directly one behind the other.

**Layout.** Little endian. `SHWB`, u32 version (3), u32 section count, then per section a
24 byte NUL padded name, u64 offset and u64 length. Sections start at multiples of 8. Most
are arrays of fixed-width rows: row `n` starts at `offset + n * row size`. A section
`x_starts` (u32) cuts another one into lists: list `n` is items `starts[n]` to
`starts[n + 1]`. A *varint* has 7 bits per byte, lowest first, the top bit set on all but the
last. A *text* is a varint length and UTF-8, *numbers* are a varint count and that many
varints, *texts* and *pairs* a varint count and that many (pairs of) texts.

**Numbers instead of ids.** An *edition* is a book in one language. Editions are numbered
from the most to the least popular (reader score relative to the most read book of their
language), so the first matches of any list are the best known ones. Editions of one book
form a *group*. Authors, credits (a name as printed), series, terms and tags have numbers of
their own. `ids` and `author_ids` lead from public ids to them.

| Section | Rows |
|---|---|
| `meta` | `key=value` lines: `format`, `month`, `languages` (codes in order) |
| `editions` | 44 bytes: u32 work id, group, offset in `cards`, series + 1, volume, cover, readers, ratings, f32 popularity 0–1, u16 year, u8 language, rating × 20, editions, cover source, 1 for companions (study guides, box sets), 0 |
| `cards` | per edition: title terms (numbers), how many belong to the main title, the same for the alternate title, subtitle terms, credits (numbers), varint count and one byte per tag, texts title, subtitle, alternate title |
| `groups`, `member_starts`/`members` | u32 unified work id; editions by language |
| `ids` | sorted u32 work id (unified, per language or old), u32 group |
| `isbns` | sorted u32 ISBN (digits 4–12 of the ISBN-13 starting with 978), u32 edition |
| `credit_authors`, `credit_starts`/`credits` | u32 author; name terms (numbers), name |
| `credit_hashes` | sorted u32 FNV-1a of the name's words joined by spaces, u32 credit |
| `credit_name_starts`/`credit_names` | per credit the terms (numbers) of its author's other names, which are in `postings` too |
| `foreign_title_starts`/`foreign_titles` | per group the terms (numbers) of its titles in languages that hold no edition, u32 max − 1 after each title. They are in `postings` and `title_hashes` of the group's most popular edition |
| `title_hashes` | sorted u32 FNV-1a of the words of a whole or main title without its leading article, u32 edition |
| `authors` | 32 bytes, one row more than authors: u32 number, credit, year born, year died, first item in `author_works`, 0, u64 bit set of languages |
| `author_works`, `author_ids` | groups, most read first; sorted u32 number or alias, u32 author |
| `people_starts`/`people` | zstd: texts language of the bio, bio; texts other names, identifiers; pairs language, translated bio |
| `series_starts`/`series`, `volume_starts`/`volumes` | name terms (numbers), name; u32 volume, u32 group |
| `details_starts`/`details` | zstd: u8 1 if the description is translated, its text, ISBNs (numbers), pairs language, machine title; then the record of `extras.bin` |
| `people_dictionary`, `details_dictionary` | zstd dictionaries of the two. Each record is a frame of its own; empty if nothing is known |
| `listed_starts`/`listed`, `listed_years` | per language its editions; parallel to it u16 year, top bit set with a cover |
| `tag_starts`/`tags` | per language its tags: texts slug, label, category, varint works, f32 rarity |
| `tagged_starts`/`tagged` | per tag, languages one after the other: places in `listed` of the language |
| `term_starts`/`terms` | every word of titles and names, folded and sorted by bytes, as `tokenize` makes them |
| `posting_starts`/`postings` | per term the editions with it in title, alternate title, series or author |
| `prefixes`, `prefix_matches` | for beginnings of more than 32 terms: u32 first term, end, first item; the 256 most popular editions with any of them. The last row only marks the end |
| `typos` | sorted u32 FNV-1a of a term's first 7 characters without up to two of them, u32 term |

Cover sources: 1 DNB (by ISBN), 2 DIGAR (file id), 3 Open Library by ISBN, 4 BookBites (by
ISBN), 5 Open Library cover id.

**Example.** The most popular books with a word in the title or by an author:

```python
import json
import mmap
import struct

parts = json.load(open("books.json"))["parts"]
with open("books.bin", "w+b") as file:
    for part in parts:
        file.write(open(part, "rb").read())
    file.flush()
    data = mmap.mmap(file.fileno(), 0)

sections = {}
for entry in range(struct.unpack_from("<I", data, 8)[0]):
    name, offset, length = struct.unpack_from("<24sQQ", data, 12 + 40 * entry)
    sections[name.rstrip(b"\0").decode()] = offset, length


def numbers(section, start, count):
    return struct.unpack_from(f"<{count}I", data, sections[section][0] + 4 * start)


def varint(at):
    value = shift = 0
    while True:
        byte = data[at]
        value |= (byte & 127) << shift
        at, shift = at + 1, shift + 7
        if byte < 128:
            return value, at


def title(edition):
    at = sections["cards"][0] + numbers("editions", 11 * edition, 3)[2]
    for extra in (1, 1, 0, 0):
        count, at = varint(at)
        for _ in range(count + extra):
            _, at = varint(at)
    tags, at = varint(at)
    length, at = varint(at + tags)
    return data[at : at + length].decode()


def term(number):
    start, end = numbers("term_starts", number, 2)
    terms = sections["terms"][0]
    return data[terms + start : terms + end].decode()


def search(word):
    low, high = 0, sections["term_starts"][1] // 4 - 2
    while low < high:
        middle = (low + high) // 2
        if term(middle).encode() < word.encode():
            low = middle + 1
        else:
            high = middle
    if term(low) != word:
        return []
    start, end = numbers("posting_starts", low, 2)
    return [title(edition) for edition in numbers("postings", start, min(end - start, 5))]


print(search("dune"))
```

A change of the layout raises `VERSION` in `src/books.rs` and `FORMAT` in bookinfo, which has to be
released and updated in `tooling/server/` first, and needs a new test fixture here and there:
`UPDATE_FIXTURE=1 cargo test fixture` in `tooling/builder/`. Readers refuse other versions.

## Build

```sh
cd android
./gradlew assembleGithubDebug
./gradlew testGithubDebugUnitTest testFdroidDebugUnitTest
./gradlew assembleGithubRelease -PlocalCatalogue=<builder out dir>
```

```sh
cd tooling/builder && cargo build --release
target/release/builder fetch <data dir> [--only <name>,...] [--dry-run] [--files 12] \
  [--connections 6] [--host-connections 8] [--retries 8] [--margin-gb 60] \
  [--max-age-days 20] [--tooling <dir>]
target/release/builder fetch --layout <data dir>
target/release/builder run <data dir> [--languages sv,fi] [--release YYYY-MM-DD[-N]] \
  [--rebase] [--threads <n>] [--parallel <languages>] [--work <dir>] \
  [--translate-minutes <n>]
target/release/builder union <union dir> <union>=<dump>...
target/release/builder survey <library>=<file>[,<file>]...
target/release/builder web <release dir> <output dir> [--bios <bios dir>]
target/release/builder qa <release dir> [qa dir]
```

A release is two commands on the build machine: `fetch` brings the data directory up to
date, `run` builds the app catalogue and the website database from it without network.
Both resume after a kill or reboot.

`fetch` downloads every source into `<data dir>` (`SOURCES` in `src/fetch.rs`): Open
Library dumps, the national library dumps, the B3Kat, K10plus, Columbia and BAnQ dumps
(newest set from their index pages), the NLLB model and the previous `catalogue-*` release into
`previous/`. Files download in parallel
(`--files`), each in several ranges (`--connections`, `--host-connections` per host) into
`<file>.part` with a `.part.json` of its URL, size and validators, so a restarted fetch
continues where it stopped and starts over only when the remote file changed. A file
younger than `--max-age-days` is not asked for again; `--margin-gb` must stay free. Tools
build what has no download (`tooling/bnf.py`, `tooling/ncl.py`, `tooling/wikidata.sh`).
The Fennica index is behind a Cloudflare challenge: `tooling/cloudflare.py` gets the
newest `Fennica-bib-*.zip` through the cloudflare-skip package of `<data dir>/venv`
(needs Chrome or Chromium; `chromium-headless-shell` gets a clearance Cloudflare then
refuses). A source that fails upstream falls back to its copy in `dumps/sources/`
(Fennica, Gutenberg, Wikidata, BNE, CiNii, LNB). `--layout` prints where `run` finds
every input (`fetch::layout`); `--dry-run` only reports what would change.

| In `<data dir>` | Holds |
|---|---|
| `dumps/` | Open Library dumps, national library dumps, `wikidata/` (TSVs), `gutenberg.rdf.gz` |
| `dumps/b3kat/`, `dumps/k10plus/`, `dumps/columbia/` | the union catalogue dumps `builder union` filters (Harvard comes from `static/harvard/`) |
| `dumps/sources/` | kept on disk, never refreshed: BNB 2018, Library of Congress 2016, BNE and CiNii parts, fallback copies |
| `static/` | dumps placed by hand: `harvard/*.bib.xml.gz`, `ndl.jsonl.gz`, `swissbook.xml.gz`, `hnm.xml.gz`, `norbok.xml.gz`, `onb.xml.gz`, `lnb_lt.jsonl.gz` |
| `previous/` | the release before: `state-*.bin`, `translations-*.bin`, `works.bin`, `manifest.json` and every segment that manifest lists |
| `venv/`, `models/nllb-200-3.3B/` | Python with `ctranslate2`, `transformers` and `cloudflare-skip`, the int8 model; without them translation is skipped |
| `<work>/union/` | the union extracts and their parts |
| `<work>/cache/` | parsed records of dumps that change rarely (BNB, LoC, union extracts; named after file sizes and dates, older ones removed; delete after changing their parsers), translated sentences |
| `<work>/bios/` | `bios-<language>.bin`, the author bios translated so far |
| `<work>/stage/<release>/` | finished stages; a run that was killed starts again at the first unfinished one, the build at the first unfinished language |
| `<work>/out/<release>/` | the app release: segments, ranks, `state-*.bin`, `translations-*.bin`, `manifest.json`, `works.bin`, `links.bin`, `extras.bin`, `people.bin` |
| `<work>/out/<release>-web/` | the website database: `books.bin.000`, … and `books.json` |

`<work>` is the data dir unless `--work` names another. Each stage is written to
`<name>.partial` and renamed when it is complete; 20 GB must be free before each.

| Stage | Does |
|---|---|
| `build` | `builder union` (skipped while its extracts are newer than the dumps), then editions, authors and signals scanned once for all languages (records parsed on all threads, absorbed in file order). Then one pass over the works per language group (`GROUPS` in `src/main.rs`: en; fr es pt nl; de pl sv fi cs et lv ru; ja zh ko hi te, it and the shared languages), each with only its own edition titles, library records and books in memory, its languages built in parallel (`--parallel`, default 4). The union sources and the Library of Congress feed several languages and load with the group holding them. The first pass reads the dump and keeps the used fields of every work in `works.jsonl`, which the later passes read instead. Writes segments, ranks, state, sidecars, `manifest-<lang>.json` and `requests-<lang>.jsonl` (works without a description in that language) |
| `pool` | merges sidecars and manifests, unifies into `works.bin` (with the previous one), QA report `qa.md`, then joins the language versions of each work: their original descriptions (machine translations skipped) and themes, plus themes named by series names → `requests-<lang>.jsonl`, `themes-<lang>.tsv` |
| `translations` | `web::requests` writes `bios-<lang>.jsonl`: author bios written in another language than a catalogue crediting the author, most read first, without those `<work>/bios` holds. Then `tooling/translate.py` once over the description requests of all languages, then the bios: model loaded once, `--translate-minutes` (default 10) for all of it, sentences cached, unfinished requests wait for the next release |
| `release` | copies the build into `out/<release>`, puts translations and pooled themes into the segments, writes the merged `manifest.json` |
| `web` | keeps the translated bios in `<work>/bios`, writes `books.bin` in parts and `books.json` (see "Website database"); the app files stay as they are |

Phones and the website do not share a limit. Every catalogue is fitted to `BUDGET_BYTES` for
phones; works without room go into `<lang>-web-<release>.bin`, and `<lang>-web-ranks-<release>.bin`
ranks all works. No manifest lists these two, only the `pool` and `web` stages read them, and
they stay in `stage/<release>/build`. Published works keep their place on phones, but where a
full catalogue locks out new well read ones, the least read give up theirs.

`--languages` builds only those catalogues: other languages' editions, titles and
eligibility are skipped (faster, less RAM); `manifest.json` lists only them. `--rebase`
starts every pack chain anew. Output does not depend on `--threads` or `--parallel`.

`survey` prints, per language and source, records, literary records, ISBNs, 30 sample
lines, the ISBNs each set of sources holds alone and the works they form together.

`tooling/wikidata.sh <dir>` writes one TSV per `tooling/wikidata/*.rq` from QLever,
labels per language; Norwegian labels are `nb`, read as `no`.

BNE (Cloudflare), CiNii (multi-day OpenSearch crawl) and the static BNB 2018 and Library
of Congress 2016 dumps live only in `dumps/sources/` on the build server; `fetch` joins the
BNE and CiNii parts into `dumps/`. Two dumps are placed by hand in `static/`: Harvard
(`HARVARD_NAME=… HARVARD_EMAIL=… python3 tooling/harvard.py <data dir>/static/harvard`
answers the Dataverse guestbook and downloads the 67 files in parallel) and NDL
(`python3 tooling/ndl.py <data dir>/static/ndl.jsonl.gz` streams the 113 GB, 26 k file
dump once and keeps ~0.4 M literary books). Swiss Book, HNM, NB Norway and ÖNB answer OAI-PMH slowly
(1–35 s a page), so they are harvested apart from the build, in parallel date windows
(HNM takes ~2 h with 16):
`python3 tooling/oai.py <base> <prefix> <data dir>/static/<name>.xml.gz [--set <set>]
[--parallel <windows>]`
(Swiss Book: `https://helveticat.nb.admin.ch/view/oai/41SNL_51_INST/request marc21 …
--set swissbook`; HNM: `http://client.asp.hunteka.hu/mnm-oai/repositories/mnmkvt-bib
MARC21 …`; NB Norway: `https://bibsys.alma.exlibrisgroup.com/view/oai/47BIBSYS_NETWORK/request
marc21 … --set norbok`; ÖNB: `https://eu02.alma.exlibrisgroup.com/view/oai/43ACC_ONB/request
marc21 … --set FULLMARC`). LIBIS pages in ~5 min:
`python3 tooling/lnb.py <data dir>/static/lnb_lt.jsonl.gz`. Refresh all seven by hand.

Flavors, set in `distributions` (`app/build.gradle.kts`):

<table>
<tr><th width="1%">Flavor</th><th width="1%">Catalogue</th><th width="1%">scan.bin</th><th width="1%">Updater</th><th width="1%">Transfer service</th><th width="1%">Release asset</th></tr>
<tr><td><code>github</code></td><td>core, ranks</td><td>yes</td><td>yes</td><td>yes</td><td><code>shelf.apk</code></td></tr>
<tr><td><code>update</code></td><td>manifest only</td><td>no</td><td>yes</td><td>yes</td><td><code>shelf-update.apk</code></td></tr>
<tr><td><code>fdroid</code></td><td>manifest only</td><td>yes</td><td>no</td><td>no</td><td><code>shelf-fdroid.apk</code></td></tr>
</table>

`fdroid` permissions: camera, internet only. `src/fdroid/AndroidManifest.xml` removes
install, foreground service and androidx dynamic receiver permissions, so transfers run
without a foreground notification.

In-app update downloads `shelf-update.apk` (smaller). Before install, bundled packs and
`scan.bin` are copied to app storage, so they survive; a full APK deletes the copies on
start. `shelf-fdroid.apk` is the F-Droid recipe's `Binaries:` reference: F-Droid
rebuilds it from source and ships it only if the builds match.

Size: only app locales and compressed native libs ship. `inter.ttf` is Inter at `opsz`
14, `wght` 400–800, without private-use glyphs (`fonttools varLib.instancer`,
`pyftsubset`).

Format with `ktlint -F "android/app/src/**/*.kt"`.

Store screenshots (root AVD `shelf-screenshots` or `SHELF_AVD`, serial `emulator-5554` or
`SHELF_SERIAL`, current build installed, `ffmpeg`):
`python3 tooling/screenshots.py [--locales en de] [--dark] [--compose-only]`.
The script keeps only work ids: `./gradlew screenshotBooks` (`ScreenshotBooks.kt`) reads
titles and covers from each catalogue pack, a reading history from its popular fiction and
the reader book's chapters with the app's own EPUB parser. Packs, Gutenberg EPUBs and covers
are cached in the temp folder and pushed with the seeded `library.json` and `reading.json`,
so no screen downloads anything. One pass per language: audiobook player, reader, home with
the dock player, library, book page, recommendations, Wrapped, then the scan. The audiobook
is a silent track per chapter. Scan shot: the emulator camera plays a rendered
book-on-table loop (`camera.mp4`, swapped per language); the recognizer reads Latin text
only. Russian, Portuguese and Italian use the English catalogue until their packs ship
(drop `catalogue` in `screenshots.py`). Labels come from `values-<lang>/strings.xml`, so
Weblate translations reach the screenshots. Hangul headlines use Noto Sans CJK KR, kana and
kanji Noto Sans CJK JP (`fc-match`); a space in a CJK headline marks its line break.

GitHub social preview: `python3 tooling/thumbnail.py [out]` → `android/design/thumbnail.jpg`
(1280×640, phones cut from en-US store screenshots). Upload it in repo Settings › Social
preview; Pages serves it as `og:image`.

Scanner bench (local `scanbench/cache` clips; `--tune` grid-searches the stop rule):

```sh
cd android
./gradlew scanBench --args="bench tune [--reuse] [--tune]"
```

## QA sets

`tooling/qa/gold.tsv`: `work⇥author⇥titles (|)⇥ISBNs (|, - none)` = one book in every
listed language, must be one work; `apart⇥author⇥title⇥author⇥title` = must stay two
works. `tooling/qa/queries.tsv`: `class⇥query⇥expected (=title|…)⇥author` for search
ranking (classes: title, author, foreign, partial, prefix, single, stopword, translit,
typo). Eval data, not unit-test fixtures.

`builder qa <release dir> [qa dir]` (sets built in, or read from `qa dir`) unifies like
`unify`, then checks gold: per catalogue the best search hit of any listed title (same
author), else a listed ISBN; `work` passes when all hits are one unified work, `apart`
when the two sides share none. Queries run a unified search (every catalogue, merged by
unified id, best score) → P@5 (relevant of top 5 ÷ 5) and MRR per class; a unified work is
relevant when one of its books matches (`=` exact title, else contained; author substring;
`-` any). Prints Markdown (unify counts, gold, ranking, failures) for the job summary;
exits non-zero only on invariant violations.

Local run (2026-10-31 dumps, all 12 languages, no DNB/LIBRIS/BN):

| Unify | Count |
|---|---|
| works / unified / multi-language | 2,611,557 / 2,413,157 / 124,066 |
| languages per work | 2: 81,369 · 3: 25,388 · 4: 9,857 · 5: 3,831 · 6: 1,800 · 7: 940 · 8: 521 · 9: 229 · 10: 80 · 11: 40 · 12: 11 |
| links: same id / Wikidata / votes / library | 191,982 / 48 / 2,679 / 3,691 |
| refused: ambiguous / language taken / Wikidata conflict | 993 / 2,311 / 32 |

Gold: work 136 pass, 67 fail; apart 66 pass, 0 fail, 9 not found. Queries P@5 / MRR:
author .47/.85, foreign .47/.75, partial .63/1.00, prefix .40/1.00, single .32/.80,
stopword .50/.75, title .38/1.00, translit .43/.65, typo .47/.92, all .45/.86. Work
failures are translations kept as separate Open Library or library works without
Wikidata, votes or shared authority (refused, not merged) and per-language join errors
(e.g. et «Kolm musketäri» on the Alice OL work). unify ≈ 16 s, qa ≈ 90 s.

## Project

<table>
<tr><th width="1%">Path</th><th width="1%">Role</th></tr>
<tr><td><code>android/</code></td><td>App</td></tr>
<tr><td><code>tooling/builder/</code></td><td>Catalogue builder (Rust)</td></tr>
<tr><td><code>tooling/suggest.mjs</code></td><td>Sends many changes and images to the review queue of <code>shlf.bid</code> from a JSON file, without the key</td></tr>
<tr><td><code>tooling/server/</code></td><td>Website, book pages, API, AVIF covers at <code>shlf.bid</code> (<a href="../tooling/server/README.md">README</a>)</td></tr>
<tr><td><code>tooling/qa/</code></td><td>Matching and search eval sets</td></tr>
<tr><td><code>tooling/</code></td><td>Screenshots, thumbnail, translation, promo, scanner model</td></tr>
</table>

## Translate

App strings (component `app`) and store listing (component `fastlane`: title, short and
full description, changelogs `1`–`16` per language under
`android/app/fastlane/metadata/android/<lang>/`) are translated on
[Hosted Weblate](https://hosted.weblate.org/engage/shelf/). Weblate opens pull requests
from its `weblate` branch. Store texts are limited to 30 (title), 80 (short), 4000 (full)
and 500 (changelog) characters. Store folders: `pt-BR` and `pt-PT` (European wording),
`it-IT`, `ru-RU`; other locales use the bare language. App languages: `APP_LANGUAGES`
(all catalogue languages plus Russian, Portuguese and Italian).

## Reporting

Use the issue templates. Security issues go to [SECURITY.md](SECURITY.md) instead of the
tracker.
