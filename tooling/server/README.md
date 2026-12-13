# Shelf server

The whole of `shlf.bid`, behind Cloudflare: the home page, book, author and series pages, the
JSON API and AVIF covers. Every page and answer takes well under a millisecond: the website
database is mapped into memory and nothing is unpacked or searched through.

| Part | Holds |
| --- | --- |
| `static/` | Pages that are the same for everyone, `openapi.json`, `robots.txt`. `index.html` is served at `/`, `name.html` at `/name`, `404.html` for missing pages |
| `static/s/` | Styles, scripts, fonts and images, named after their content. Run `./hash-assets.sh` after changing one. `swagger_*` is [Swagger UI](https://github.com/swagger-api/swagger-ui) 5.17.14 (Apache-2.0), unchanged |
| `templates/`, `src/pages.rs`, `src/pages/` | Book, author, series, language and search pages (askama) |
| `src/api.rs` | JSON API: checks the parameters, [`bookinfo`](https://github.com/tn3w/bookinfo) answers. The tests check every answer against `openapi.json` |
| `src/shelf.rs` | The books, facts and translations `bookinfo` reads, and their addresses on the site |
| `src/edits.rs`, `src/edits/` | Facts added in the editor: `rules.rs` has the fields, `page.rs` reads sources, `guard.rs` keeps bots away, `log.rs` stores and undoes |
| `src/covers.rs` | Fetches, trims, encodes and keeps covers |
| `src/sitemap.rs`, `src/requests.rs` | Run after a build: sitemaps, and texts to translate |
| `src/lib.rs` | `router()`: the dynamic routes, one address per page, caching, loading |
| `src/main.rs` | Runs the site alone |

## Running

```sh
cargo run --release -- <catalogues> <data> <covers> [address]
```

| Directory | Contains |
| --- | --- |
| `<catalogues>` | `catalogue-<date>/` with the parts of `books.bin` and, uploaded last, `books.json`. The newest complete one is used |
| `<data>` | `facts.jsonl` from `tooling/lab`, `translations/` from `tooling/translate.py`, `sitemap.xml` and `sitemap/`, `edits.jsonl` and `edits.key` of the editor. All optional |
| `<covers>` | Encoded covers and what could not be found, filled by the server |

Everything is checked once a minute and swapped as a whole; broken files keep what is loaded.
Replace files by renaming, never by writing into them: they are mapped. An old catalogue may
be deleted as soon as the new one is served.

```sh
shelf-site sitemap <catalogue-<date>> <data>            # sitemap.xml and sitemap/
shelf-site requests <catalogue-<date>> <data> <output>  # requests for translate.py
```

The program serves plain HTTP without security headers or compression. `shlf.bid` runs the
same `router()` inside a larger server that adds both.

## Editor

`/edit` adds facts about books and authors, without an account. It is closed unless
`<data>/edits.key` holds the SHA-256 of a key, and then only opens with it:
`/edit#key=<key>&page=/b/10/en`. What follows `#` never reaches a log. Delete the file to
close the editor at once.

No check tells people from programs for certain, so spam has to be impossible to write:

- **Fixed fields.** Batches follow `static/edit.schema.json`: a field, a value, a source.
  No descriptions, no links, nothing that is an opinion.
- **Proof.** The server reads the source and takes a fact only if the page is called like the
  book or author and says the value word for word. Sources are Wikipedia, as it was a week
  ago, ISFDB and the BnF. No other address is ever fetched.
- **Only gaps.** Known values cannot be replaced or removed.
- **Cost.** Each batch needs a puzzle (SHA-256, harder with use) that is signed for one
  network and counts once. Requests must come from the page itself.
- **Limits** per network (/24 or /48), per book or author, and for everyone per hour.
- **No Tor.** Neither over the onion address nor from exits: Cloudflare's country `T1` and
  the Tor Project's list, without which nobody can edit. The proxy in front must set
  `X-Visitor-Address` itself and drop the one of visitors.

Facts are on the pages a second later. With `PURGE_ZONE` and `PURGE_TOKEN` (a Cloudflare
token that may only purge) Cloudflare forgets the changed pages too.

The log `edits.jsonl` is only added to and holds no addresses, just a name for a network that
changes every day. To undo a batch, or all of such an editor:

```sh
shelf-site undo <data> <batch or editor>
```

## Behaviour

- **Ids.** Books have one id in all languages, series the id of their first volume. Old ids,
  ids of single languages and author aliases answer 301. A language a book, author or series
  lacks answers 301 to one it has.
- **Addresses.** Leading zeros, trailing slashes and unknown parameters answer 301, so every
  page has one entry in Cloudflare's cache.
- **Languages.** A page shows titles, names and descriptions of its language. Other editions
  only fill gaps. Lists show books in the page's language where they exist.
- **Search.** Looks for all words as typed, the last one also as a beginning. Only if that
  finds too little, for all but one word, then with up to two typos per word, then for any
  word. Candidates come in order of popularity and are ranked by title, author and series
  matches. Each step has a fixed budget.
- **Series** are resolved by `builder`: the catalogue's own series, gaps filled from other
  languages whose numbering agrees.
- **Caching.** Pages, JSON and redirects: 7 days at Cloudflare, with an `ETag` that changes
  with the data and with every start. Covers: forever. `/random`: never. Errors have no
  policy.
- **API errors** are `{"error":{"code","message"}}` with `invalid_parameter` 400, `not_found`
  404, `unavailable` 503 and, from Cloudflare, `rate_limited` 429.
- **Covers** come from the catalogue's source, else by ISBN, else from the Open Library record.
  Sources without a cover are asked again after 30 days, those that fail after 15 minutes.
