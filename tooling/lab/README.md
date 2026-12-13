# Shelf research crawler

Library crate (`lab`) that fills gaps in the Shelf catalogue with facts from book sites.
`lab serve` runs the whole campaign. Single steps: `cargo run -- <command>` (`wikidata`,
`lists`, `seed <n>`, `run <work|author> <id>`, `dedupe`, `export <path>`).

What it does:

- Keeps a queue of catalogue works and authors in SQLite, refilled from the catalogue by
  popularity (language by language, page by page) and rerun after a version bump or
  90 days, so it never runs dry.
- Visits the pages a work or author has on book sites (from Wikidata external ids or a
  site search), parses them into facts and keeps a fact only when a crawled site gave it
  and neither the catalogue nor Wikidata already has it. Facts two sites agree on are
  marked confirmed.
- Maps free-text labels to catalogue tags by rules and takes summaries in missing
  languages from Wikipedia.
- Describes later volumes of a series that have no text of their own by their place in it
  and what the first volume is about, and queues the other volumes. Texts of book sites
  are never copied.
- Loads a weekly Wikidata extract from QLever into `wd` tables (claims, labels and short
  descriptions); the export adds those values directly instead of storing them as
  crawled facts, and short descriptions fill descriptions and bios in other languages.
- Sources include Goodreads, ISFDB, FantLab, Hardcover, Babelio, StoryGraph, LiveLib,
  SensCritique, Bédéthèque, Fancyclopedia, Reactor, Fantastic Fiction and Project
  Runeberg, reached through the Wikidata ids of a work or author.
- Reads award lists weekly (SFADB, Hugo, Booker, Nobel, National Book, NBCC, Carnegie,
  CWA Daggers, Deutscher Buchpreis, Goodreads Choice, BBC Big Read) and matches entries to
  catalogue works by normalized title and author.
- Writes `LAB_EXPORT` (JSON lines) that the server merges into its pages as `facts.jsonl`.

Politeness: robots.txt is fetched once per origin and its disallow rules and crawl delay
are honoured; at least 3 s between requests to one host (the crawl delay, capped at 30 s,
when larger); pages are cached for 30 days; at most 4 MiB per page; redirects only to
public http(s) hosts (no LAN or loopback). Headless Chromium is used only when a plain
fetch is blocked or too thin. Sources the catalogue already imports from dumps (Open
Library, Wikipedia, national libraries, VIAF, ISNI, Gutenberg, Google Books, Amazon) are
never crawled.

Settings: `LAB_DB`, `LAB_EXPORT`, `LAB_PARALLEL` (2), `LAB_PAUSE` (2 s),
`LAB_BROWSER`, `LAB_PROFILE`. Tests need no network, browser or model.

Missing works of an author are listed only when Wikidata has both an English Wikipedia
article and a Goodreads id for them, they are not short stories, poems or essays (by
class or form of work), and no catalogue title matches them, typos included.
