#!/usr/bin/env python3
"""Translate builder description requests into translations-<lang>.bin segments.

Reads a jobs file, one JSON object per line: `requests` (requests-<lang>.jsonl from the
builder), `output` (translations-<lang>.bin to write), `language` and optionally
`previous` (translations-<lang>.bin to merge into). The model is loaded once, on the
first sentence no job has cached. `--minutes` or `--until` (local HH:MM) bound all jobs
together, each job getting an even share of the time left: requests left over stay out
of the output and are asked for again by the next build.

With `--inbox` it runs as a service instead: it keeps translating the requests files
`<kind>-<lang>.jsonl` (kind `requests`, `bios` or `titles`) the build or the server drop
into the inbox directories, a few requests of every file in turn, into
`translations-`, `bios-` and `titles-<lang>.bin` in `--output`, rewritten every
`--flush` minutes and on exit, then waits for new requests.
"""

import argparse
import hashlib
import json
import re
import signal
import sys
import time
import zlib
from pathlib import Path

MAGIC = b"SHLT"
VERSION = 1
MODEL = "facebook/nllb-200-3.3B"
NLLB_CODES = {
    "en": "eng_Latn",
    "de": "deu_Latn",
    "fr": "fra_Latn",
    "es": "spa_Latn",
    "et": "est_Latn",
    "pt": "por_Latn",
    "it": "ita_Latn",
    "nl": "nld_Latn",
    "sv": "swe_Latn",
    "da": "dan_Latn",
    "pl": "pol_Latn",
    "cs": "ces_Latn",
    "ko": "kor_Hang",
    "fi": "fin_Latn",
    "ja": "jpn_Jpan",
    "lv": "lvs_Latn",
    "lt": "lit_Latn",
    "ru": "rus_Cyrl",
    "te": "tel_Telu",
    "hi": "hin_Deva",
    "zh": "zho_Hant",
    "no": "nob_Latn",
    "hu": "hun_Latn",
    "ro": "ron_Latn",
    "tr": "tur_Latn",
    "hr": "hrv_Latn",
    "ca": "cat_Latn",
    "el": "ell_Grek",
    "uk": "ukr_Cyrl",
    "bg": "bul_Cyrl",
    "sr": "srp_Cyrl",
    "ar": "arb_Arab",
    "he": "heb_Hebr",
}
UNSPACED = {"ja", "zh"}
TWO_BYTE_SCRIPTS = ("el", "uk", "bg", "sr", "ar", "he")
BYTES_PER_LETTER = {"te": 3, "hi": 3} | dict.fromkeys(TWO_BYTE_SCRIPTS, 2)
PLACEHOLDER = "@{}@"
PLACEHOLDER_PATTERN = re.compile(r"@\s?(\d{1,2})\s?@")
AGE_NOTE = re.compile(
    r"[\s(]*\b(?:vanaf|ab|dès|à partir de|a partir de|från|from|ages?|od|alates)\s+"
    r"(?:ca\.|ungefähr|about|circa)?\s*\d{1,2}(?:\s*[-–]\s*\d{1,2})?\s*\+?\s*"
    r"(?:jaar|jahren?|j\.|ans|años|år|years?|lat|let|aastat|aastast|and up)?[.)]*\s*$",
    re.IGNORECASE,
)
CITATION = re.compile(r"\s?\[\d{1,3}\]")
QUOTES = "\"\u201c\u201d\u201e"
SENTENCE_BREAK = re.compile(r"(?<=[.!?…])[ \t]+(?=[\"'“„(\[]?[A-Z0-9])")
LONG_SENTENCE = re.compile(r"(?<=[;:,])[ \t]+")
MAX_SENTENCE_CHARS = 400
MIN_SHOUT_BYTES = 4
MIN_SHOUTED_WORDS = 3
ABBREVIATIONS = {
    "st", "mr", "mrs", "ms", "dr", "prof", "vol", "no", "jr", "sr", "vs", "etc",
    "ed", "pp", "al", "inc", "ltd", "co", "dept", "est", "ca", "approx",
    "nr", "art", "blz", "bijv", "drs", "ir", "dott", "sig", "sra", "dra",
}
MIN_LENGTH_RATIO = 0.5
MAX_LENGTH_RATIO = 2.5
REPEAT_LIMIT = 3
COPIED_SHARE = 0.3
WORD = re.compile(r"\w+")
SENTENCE_ENDS = (".", "!", "?", "…", "。")
KINDS = {"requests": "translations", "bios": "bios", "titles": "titles"}


def load_requests(path):
    with open(path, encoding="utf-8") as handle:
        return [json.loads(line) for line in handle if line.strip()]


def protected_terms(request):
    terms = [request["source_title"], *request["authors"]]
    parts = [part for term in terms for part in term.split(", ")]
    wanted = {term.strip() for term in terms + parts if len(term.strip()) > 3}
    return sorted(wanted, key=len, reverse=True)


def local_title(request, term, text):
    if term != request["source_title"]:
        return term
    quoted = f'"{term}"' in text or f"'{term}'" in text
    if not text.startswith(term) and not quoted:
        return term
    return request["title"].rstrip(" .")


def protect(text, request):
    replacements = {}
    for term in protected_terms(request):
        if term not in text:
            continue
        token = PLACEHOLDER.format(len(replacements))
        replacements[token] = (term, local_title(request, term, text))
        text = text.replace(term, token)
    return text, replacements


def balanced(text):
    if not text.startswith(tuple(QUOTES)):
        return text
    if sum(text.count(quote) for quote in QUOTES) % 2 == 0:
        return text
    return text[1:].lstrip()


def restore(text, replacements, original=False):
    text = CITATION.sub("", text).replace("**", "")
    text = PLACEHOLDER_PATTERN.sub(lambda match: PLACEHOLDER.format(match[1]), text)
    for token, (term, value) in replacements.items():
        text = text.replace(token, term if original else value)
    return text if original else balanced(text)


def abbreviated(sentence):
    last = sentence.split()[-1] if sentence.split() else ""
    if not last.endswith("."):
        return False
    word = last[:-1].strip("(\"'").lower()
    return word in ABBREVIATIONS or len(word) == 1


def joined(pieces):
    merged = []
    for piece in pieces:
        if merged and abbreviated(merged[-1]):
            merged[-1] = f"{merged[-1]} {piece}"
            continue
        merged.append(piece)
    return merged


def sentences(paragraph):
    pieces = []
    for sentence in joined(SENTENCE_BREAK.split(paragraph)):
        if len(sentence) <= MAX_SENTENCE_CHARS:
            pieces.append(sentence)
            continue
        pieces.extend(chunked(sentence))
    return [piece for piece in pieces if piece.strip()]


def chunked(sentence):
    chunks, current = [], ""
    for part in LONG_SENTENCE.split(sentence):
        if current and len(current) + len(part) > MAX_SENTENCE_CHARS:
            chunks.append(current)
            current = ""
        current = f"{current} {part}".strip()
    return chunks + [current] if current else chunks


def unshout(text):
    words = text.split(" ")
    shouted = [word for word in words if word.isupper() and len(word) >= MIN_SHOUT_BYTES]
    if len(shouted) < MIN_SHOUTED_WORDS:
        return text
    return " ".join(word.title() if word in shouted else word for word in words)


def layout(text):
    paragraphs = unshout(text).split("\n\n")
    return [sentences(paragraph) for paragraph in paragraphs]


def rejoin(paragraphs, language):
    joiner = "" if language in UNSPACED else " "
    return "\n\n".join(joiner.join(paragraph) for paragraph in paragraphs)


def repeats(text):
    words = text.split()
    grams = [" ".join(words[index : index + 3]) for index in range(len(words) - 2)]
    runs, previous, run = 1, None, 1
    for gram in grams:
        run = run + 1 if gram == previous else 1
        runs = max(runs, run)
        previous = gram
    return runs


def quadgrams(text):
    words = WORD.findall(text.lower())
    return {tuple(words[index : index + 4]) for index in range(len(words) - 3)}


def copied(source, target):
    grams = quadgrams(source)
    return bool(grams) and len(grams & quadgrams(target)) > COPIED_SHARE * len(grams)


def rejection(source, target, replacements, language):
    if not target.strip():
        return "empty"
    target_bytes = len(target.encode()) / BYTES_PER_LETTER.get(language, 1)
    ratio = target_bytes / max(len(source.encode()), 1)
    if not MIN_LENGTH_RATIO <= ratio <= MAX_LENGTH_RATIO:
        return f"length {ratio:.2f}"
    if any(token not in target for token in replacements):
        return "placeholder lost"
    if repeats(target) >= REPEAT_LIMIT:
        return "repetition"
    if target.strip() == source.strip() or copied(source, target):
        return "untranslated"
    return None


class Engine:
    def __init__(self, options):
        self.options = options
        self.loaded = None

    def aim(self, language):
        self.name = f"{MODEL}:{language}"
        self.target = NLLB_CODES[language]

    def load(self):
        import ctranslate2
        from transformers import AutoTokenizer

        options = self.options
        path = Path(options.models_dir) / MODEL.split("/")[-1]
        translator = ctranslate2.Translator(
            str(path),
            device=options.device,
            compute_type=options.compute_type,
            intra_threads=options.threads,
        )
        return translator, AutoTokenizer.from_pretrained(str(path))

    def encode(self, tokenizer, source, piece):
        tokenizer.src_lang = NLLB_CODES.get(source, NLLB_CODES["en"])
        return tokenizer.convert_ids_to_tokens(tokenizer(piece).input_ids)

    def translate(self, pairs, beam_size, batch_tokens):
        self.loaded = self.loaded or self.load()
        translator, tokenizer = self.loaded
        tokens = [self.encode(tokenizer, source, piece) for source, piece in pairs]
        results = translator.translate_batch(
            tokens,
            target_prefix=[[self.target]] * len(tokens),
            beam_size=beam_size,
            max_batch_size=batch_tokens,
            batch_type="tokens",
            max_decoding_length=512,
            replace_unknowns=True,
        )
        return [self.decode(tokenizer, result.hypotheses[0]) for result in results]

    def decode(self, tokenizer, hypothesis):
        ids = tokenizer.convert_tokens_to_ids(hypothesis[1:])
        return tokenizer.decode(ids, skip_special_tokens=True)


def cache_key(model, pair):
    source, text = pair
    return hashlib.sha256(f"{model}\n{source}\n{text}".encode()).hexdigest()[:32]


def cache_rows(handle):
    for line in handle:
        try:
            yield json.loads(line)
        except json.JSONDecodeError:
            continue


def load_cache(path):
    if not path or not Path(path).exists():
        return {}
    with open(path, encoding="utf-8") as handle:
        return {row["key"]: row["text"] for row in cache_rows(handle)}


def save_cache(path, fresh):
    if not path or not fresh:
        return
    with open(path, "a", encoding="utf-8") as handle:
        for key, text in fresh.items():
            handle.write(json.dumps({"key": key, "text": text}) + "\n")


def varint(buffer, value):
    while value >= 0x80:
        buffer.append(value & 0x7F | 0x80)
        value >>= 7
    buffer.append(value)


def read_segment(path):
    if not path or not Path(path).exists():
        return {}
    blob = Path(path).read_bytes()
    body = zlib.decompressobj(-zlib.MAX_WBITS).decompress(blob[8:])
    translations, cursor, work = {}, 0, 0
    while cursor < len(body):
        delta, cursor = read_varint(body, cursor)
        length, cursor = read_varint(body, cursor)
        work += delta
        translations[work] = body[cursor : cursor + length].decode("utf-8")
        cursor += length
    return translations


def read_varint(body, cursor):
    value, shift = 0, 0
    while True:
        byte = body[cursor]
        cursor += 1
        value |= (byte & 0x7F) << shift
        if byte < 0x80:
            return value, cursor
        shift += 7


def write_segment(path, translations):
    body = bytearray()
    previous = 0
    for work in sorted(translations):
        varint(body, work - previous)
        text = translations[work].encode("utf-8")
        varint(body, len(text))
        body += text
        previous = work
    compressor = zlib.compressobj(9, zlib.DEFLATED, -zlib.MAX_WBITS)
    blob = compressor.compress(bytes(body)) + compressor.flush()
    Path(path).write_bytes(MAGIC + VERSION.to_bytes(4, "little") + blob)


def save_segment(path, translations):
    partial = Path(f"{path}.partial")
    write_segment(partial, translations)
    partial.replace(path)


def prepare(requests):
    prepared = []
    for request in requests:
        request["text"] = AGE_NOTE.sub("", request["text"]).strip()
        masked, replacements = protect(request["text"], request)
        prepared.append((request, masked, replacements, layout(masked)))
    return prepared


def flatten(prepared):
    pairs = []
    for request, _, _, paragraphs in prepared:
        source = request.get("source_language")
        pairs.extend((source, piece) for paragraph in paragraphs for piece in paragraph)
    return pairs


def regroup(prepared, translated):
    grouped, cursor = [], 0
    for _, _, _, paragraphs in prepared:
        shaped = []
        for paragraph in paragraphs:
            shaped.append(translated[cursor : cursor + len(paragraph)])
            cursor += len(paragraph)
        grouped.append(shaped)
    return grouped


def unmasked(request, replacements, paragraphs):
    source = request.get("source_language")
    pieces = [piece for paragraph in paragraphs for piece in paragraph]
    return [(source, restore(piece, replacements, original=True)) for piece in pieces]


def retry_unmasked(engine, prepared, grouped, options):
    cache, retried = options.sentences, []
    for index, ((request, _, replacements, paragraphs), translated) in enumerate(
        zip(prepared, grouped)
    ):
        joined = " ".join(piece for paragraph in translated for piece in paragraph)
        if not all(token in joined for token in replacements):
            retried.append((index, unmasked(request, replacements, paragraphs)))
    fill(engine, [pair for _, pairs in retried for pair in pairs], options)
    for index, pairs in retried:
        if not all(cache_key(engine.name, pair) in cache for pair in pairs):
            continue
        entry = prepared[index]
        entry[2].clear()
        done = [cache[cache_key(engine.name, pair)] for pair in pairs]
        grouped[index] = regroup([entry], done)[0]
    return grouped


def is_cached(engine, cache, entry):
    return all(cache_key(engine.name, pair) in cache for pair in flatten([entry]))


def fill(engine, pairs, options):
    cache = options.sentences
    missing = [pair for pair in pairs if cache_key(engine.name, pair) not in cache]
    unique = list(dict.fromkeys(missing))
    started = time.time()
    for index in range(0, len(unique), options.chunk):
        if time.time() > options.share:
            print("stopped at the end of its time share", file=sys.stderr)
            break
        batch = unique[index : index + options.chunk]
        done = engine.translate(batch, options.beam, options.batch)
        fresh = {cache_key(engine.name, pair): text for pair, text in zip(batch, done)}
        save_cache(options.cache, fresh)
        cache.update(fresh)
        report(index + len(batch), len(unique), started)


def translate_requests(engine, requests, options):
    prepared = prepare(requests)
    cache = options.sentences
    fill(engine, flatten(prepared), options)
    prepared = [entry for entry in prepared if is_cached(engine, cache, entry)]
    translated = [cache[cache_key(engine.name, pair)] for pair in flatten(prepared)]
    grouped = regroup(prepared, translated)
    return prepared, retry_unmasked(engine, prepared, grouped, options)


def report(done, total, started):
    elapsed = time.time() - started
    rate = done / max(elapsed, 0.001)
    remaining = (total - done) / max(rate, 0.001)
    print(
        f"{done}/{total} sentences, {rate:.0f}/s, {remaining / 60:.1f} min left",
        file=sys.stderr,
        flush=True,
    )


def ending_like(source, target):
    if source.rstrip().endswith(SENTENCE_ENDS):
        return target
    return target.rstrip(".。")


def collect(prepared, grouped, language):
    translations, rejected = {}, {}
    for (request, masked, replacements, _), paragraphs in zip(prepared, grouped):
        target = rejoin(paragraphs, language)
        reason = rejection(masked, target, replacements, language)
        if reason:
            rejected[request["work"]] = reason
            continue
        restored = restore(target, replacements)
        translations[request["work"]] = ending_like(request["text"], restored)
    return translations, rejected


def summarize(requests, translations, rejected, merged):
    print(f"requests {len(requests)}", file=sys.stderr)
    print(f"translated {len(translations)}, total {len(merged)}", file=sys.stderr)
    reasons = {}
    for reason in rejected.values():
        key = reason.split(" ")[0]
        reasons[key] = reasons.get(key, 0) + 1
    for reason, count in sorted(reasons.items(), key=lambda row: -row[1]):
        print(f"rejected {reason}: {count}", file=sys.stderr)


def request_name(path):
    kind, _, language = Path(path).stem.partition("-")
    return (kind, language) if kind in KINDS and language in NLLB_CODES else None


def inbox_requests(inboxes):
    queued = {}
    for inbox in inboxes:
        for path in sorted(Path(inbox).glob("*.jsonl")):
            named = request_name(path)
            if not named:
                continue
            try:
                loaded = load_requests(path)
            except (OSError, ValueError) as error:
                print(f"{path}: skipped, {error}", file=sys.stderr)
                continue
            requests = queued.setdefault(named, {})
            for request in loaded:
                requests.setdefault(request["work"], request)
    order = list(KINDS)
    ordered = sorted(queued, key=lambda named: (order.index(named[0]), named[1]))
    return [(named, list(queued[named].values())) for named in ordered]


class Store:
    def __init__(self, directory):
        self.directory = Path(directory)
        self.directory.mkdir(parents=True, exist_ok=True)
        self.texts = {}
        self.dirty = set()

    def get(self, name):
        if name not in self.texts:
            self.texts[name] = read_segment(self.directory / name)
        return self.texts[name]

    def add(self, name, translations):
        self.get(name).update(translations)
        if translations:
            self.dirty.add(name)

    def flush(self):
        for name in sorted(self.dirty):
            save_segment(self.directory / name, self.texts[name])
        self.dirty.clear()


def translate_group(engine, group, language, chosen):
    engine.aim(language)
    prepared, grouped = translate_requests(engine, group, chosen)
    translations, _ = collect(prepared, grouped, language)
    return translations


def serve_round(engine, store, failed, chosen):
    worked = False
    for (kind, language), requests in inbox_requests(chosen.inbox):
        name = f"{KINDS[kind]}-{language}.bin"
        finished = store.get(name).keys() | failed.setdefault(name, set())
        pending = [request["work"] for request in requests]
        pending = [work for work in pending if work not in finished]
        if not pending:
            continue
        wanted = set(pending[: chosen.group])
        group = [request for request in requests if request["work"] in wanted]
        translations = translate_group(engine, group, language, chosen)
        store.add(name, translations)
        failed[name] |= wanted - translations.keys()
        left = len(pending) - len(wanted)
        print(f"{name}: {len(translations)}/{len(wanted)}, {left} left", file=sys.stderr)
        worked = True
        if time.time() > chosen.flush_at:
            store.flush()
            chosen.flush_at = time.time() + 60 * chosen.flush
    return worked


def serve(engine, chosen):
    store, failed = Store(chosen.output), {}
    chosen.share = float("inf")
    chosen.flush_at = time.time() + 60 * chosen.flush
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    try:
        while True:
            worked = serve_round(engine, store, failed, chosen)
            store.flush()
            if not worked:
                time.sleep(chosen.idle)
    finally:
        store.flush()


def options():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "jobs", nargs="?", help="JSON lines: requests, output, language, previous"
    )
    parser.add_argument("--models-dir", default="models")
    parser.add_argument("--cache", default="cache.jsonl")
    parser.add_argument("--device", default="cpu")
    parser.add_argument("--compute-type", default="int8")
    parser.add_argument("--threads", type=int, default=0, help="CPU threads")
    parser.add_argument("--beam", type=int, default=1)
    parser.add_argument("--batch", type=int, default=8192)
    parser.add_argument("--chunk", type=int, default=20000)
    parser.add_argument("--minutes", type=float, help="stop starting new chunks after this")
    parser.add_argument("--until", help="local HH:MM after which no new chunks start")
    parser.add_argument("--inbox", action="append", help="serve requests from here")
    parser.add_argument("--output", default="translations", help="served results")
    parser.add_argument("--group", type=int, default=8, help="requests per file turn")
    parser.add_argument("--flush", type=float, default=10, help="minutes between saves")
    parser.add_argument("--idle", type=float, default=60, help="seconds between checks")
    chosen = parser.parse_args()
    if not chosen.jobs and not chosen.inbox:
        parser.error("give a jobs file or --inbox")
    return chosen


def deadline(chosen):
    ends = [time.time() + 60 * chosen.minutes] if chosen.minutes else []
    if chosen.until:
        hour, minute = map(int, chosen.until.split(":"))
        today = time.localtime()
        until = (*today[:3], hour, minute, 0, 0, 0, -1)
        ends.append(time.mktime(until))
    return min(ends, default=float("inf"))


def run(engine, job, chosen):
    requests = load_requests(job["requests"])
    engine.aim(job["language"])
    prepared, grouped = translate_requests(engine, requests, chosen)
    translations, rejected = collect(prepared, grouped, job["language"])
    merged = read_segment(job.get("previous")) | translations
    save_segment(job["output"], merged)
    print(f"{job['language']}:", file=sys.stderr)
    summarize(requests, translations, rejected, merged)


def main():
    chosen = options()
    end = deadline(chosen)
    chosen.sentences = load_cache(chosen.cache)
    engine = Engine(chosen)
    if chosen.inbox:
        return serve(engine, chosen)
    jobs = load_requests(chosen.jobs)
    for index, job in enumerate(jobs):
        chosen.share = time.time() + (end - time.time()) / (len(jobs) - index)
        run(engine, job, chosen)
    status = Path("/proc/self/status").read_text()
    peak = int(status.split("VmHWM:")[1].split()[0]) // 1024
    print(f"translator peak memory {peak} MB", file=sys.stderr)


if __name__ == "__main__":
    main()
