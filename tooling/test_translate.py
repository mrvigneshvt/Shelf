import json
import tempfile
import time
import unittest
from argparse import Namespace
from pathlib import Path

import translate


class ReversingEngine(translate.Engine):
    def __init__(self):
        super().__init__(None)
        self.translated = []

    def translate(self, pairs, beam_size, batch_tokens):
        self.translated.extend(pairs)
        return [" ".join(word[::-1] for word in text.split()) for _, text in pairs]


def request(work, text, title="", authors=()):
    return {
        "work": work,
        "title": title,
        "source_title": title,
        "authors": list(authors),
        "source_language": "en",
        "text": text,
    }


def write_requests(path, requests):
    lines = "".join(json.dumps(request) + "\n" for request in requests)
    Path(path).write_text(lines, encoding="utf-8")


def chosen(directory, **overrides):
    defaults = dict(
        inbox=[str(directory / "inbox")],
        output=str(directory / "out"),
        cache=str(directory / "cache.jsonl"),
        sentences={},
        chunk=64,
        beam=1,
        batch=1024,
        group=2,
        flush=10,
        flush_at=time.time() + 600,
        share=float("inf"),
    )
    return Namespace(**defaults | overrides)


class ServeTest(unittest.TestCase):
    def setUp(self):
        self.directory = Path(tempfile.mkdtemp())
        (self.directory / "inbox").mkdir()

    def test_every_file_gets_a_turn_and_results_survive_a_restart(self):
        inbox = self.directory / "inbox"
        descriptions = [
            request(work, f"A long story number {work} about a quiet town.")
            for work in (3, 1, 2)
        ]
        write_requests(inbox / "requests-de.jsonl", descriptions)
        write_requests(inbox / "titles-fr.jsonl", [request(9, "The Silent Town")])
        write_requests(inbox / "notes-de.jsonl", [request(5, "Skipped entirely.")])
        options = chosen(self.directory)
        engine, store, failed = ReversingEngine(), translate.Store(options.output), {}

        self.assertTrue(translate.serve_round(engine, store, failed, options))
        self.assertEqual(sorted(store.get("translations-de.bin")), [1, 3])
        self.assertEqual(store.get("titles-fr.bin"), {9: "ehT tneliS nwoT"})
        store.flush()

        restarted = translate.Store(options.output)
        self.assertEqual(sorted(restarted.get("translations-de.bin")), [1, 3])
        engine.translated.clear()
        self.assertTrue(translate.serve_round(engine, restarted, {}, options))
        self.assertEqual(sorted(restarted.get("translations-de.bin")), [1, 2, 3])
        self.assertEqual(len(engine.translated), 1)
        self.assertFalse(translate.serve_round(engine, restarted, {}, options))

    def test_rejected_requests_are_not_retried_in_a_loop(self):
        inbox = self.directory / "inbox"
        write_requests(inbox / "bios-de.jsonl", [request(4, "kayak level")])
        options = chosen(self.directory)
        engine, store, failed = ReversingEngine(), translate.Store(options.output), {}
        self.assertTrue(translate.serve_round(engine, store, failed, options))
        self.assertEqual(store.get("bios-de.bin"), {})
        self.assertFalse(translate.serve_round(engine, store, failed, options))

    def test_requests_of_several_inboxes_merge_first_one_winning(self):
        lab = self.directory / "lab"
        lab.mkdir()
        write_requests(self.directory / "inbox/bios-de.jsonl", [request(1, "Built.")])
        write_requests(lab / "bios-de.jsonl", [request(1, "Lab."), request(2, "Lab.")])
        (lab / "titles-de.jsonl").write_text('{"work": 3, "te', encoding="utf-8")
        found = translate.inbox_requests([self.directory / "inbox", lab])
        self.assertEqual(len(found), 1)
        texts = [entry["text"] for entry in found[0][1]]
        self.assertEqual(found[0][0], ("bios", "de"))
        self.assertEqual(texts, ["Built.", "Lab."])


class BatchTest(unittest.TestCase):
    def test_jobs_merge_into_the_previous_file(self):
        directory = Path(tempfile.mkdtemp())
        previous, output = directory / "previous.bin", directory / "output.bin"
        translate.write_segment(previous, {7: "Kept."})
        requests = directory / "requests-de.jsonl"
        write_requests(requests, [request(8, "A small house stood near the river.")])
        job = {
            "requests": str(requests),
            "output": str(output),
            "language": "de",
            "previous": str(previous),
        }
        options = chosen(directory, share=float("inf"))
        translate.run(ReversingEngine(), job, options)
        found = translate.read_segment(output)
        self.assertEqual(found[7], "Kept.")
        self.assertEqual(found[8], "A llams esuoh doots raen eht .revir")


class TextTest(unittest.TestCase):
    def test_titles_lose_the_period_the_model_adds(self):
        self.assertEqual(translate.ending_like("Stille", "Silence."), "Silence")
        self.assertEqual(translate.ending_like("Ende.", "End."), "End.")

    def test_a_cut_off_cache_line_is_skipped(self):
        path = Path(tempfile.mkdtemp()) / "cache.jsonl"
        path.write_text('{"key": "a", "text": "A"}\n{"key": "b", "te', encoding="utf-8")
        self.assertEqual(translate.load_cache(path), {"a": "A"})


if __name__ == "__main__":
    unittest.main()
