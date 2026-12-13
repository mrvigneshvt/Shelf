import gzip
import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import downloads

BIG = b"0123456789" * 3


def release(tag, **files):
    assets = [
        {
            "name": name.replace("_", "."),
            "size": len(content),
            "browser_download_url": content,
        }
        for name, content in files.items()
    ]
    return {"tag_name": tag, "assets": assets}


class DownloadsTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.data = Path(directory.name)
        self.fetched = []
        for name, value in {"LIMIT": 12, "BADGES": [], "download": self.download}.items():
            patched = mock.patch.object(downloads, name, value)
            patched.start()
            self.addCleanup(patched.stop)

    def download(self, content, target, size):
        self.fetched.append(target.name)
        target.write_bytes(content)

    def build(self, *releases):
        lab = self.data / "extended.jsonl"
        lab.write_text("{}\n")
        return downloads.build(releases, self.data, lab)

    def test_large_catalogue_files_are_served_in_parts(self):
        new = release("catalogue-2026-12-12", books_bin=BIG, small_bin=b"small")
        old = release("catalogue-2026-12-10", books_bin=BIG)
        site = self.build(new, old)
        served = site / "catalogue-2026-12-12"
        entry = json.loads((served / "parts.json").read_text())["books.bin"]
        parts = [f"books.bin.00{number}" for number in range(3)]
        self.assertEqual(entry["parts"], parts)
        joined = b"".join((served / part).read_bytes() for part in parts)
        self.assertEqual(joined, BIG)
        self.assertEqual(entry["sha256"], hashlib.sha256(BIG).hexdigest())
        self.assertEqual(gzip.decompress((served / "lab.jsonl.gz").read_bytes()), b"{}\n")
        self.assertFalse((served / "books.bin").exists())
        self.assertEqual(list((site / "catalogue-2026-12-10").iterdir()), [])
        self.build(new, old)
        self.assertEqual(self.fetched, ["books.bin", "small.bin"])

    def test_replaced_files_are_downloaded_again(self):
        def parts(first, updated):
            new = release("catalogue-2026-12-12", books_bin_000=first)
            digest = "sha256:" + hashlib.sha256(first).hexdigest()
            new["assets"][0] |= {"updated_at": updated, "digest": digest}
            return new

        self.build(release("catalogue-2026-12-12", books_bin=BIG))
        self.build(parts(b"new part 0", "2999-01-01T00:00:00Z"))
        site = self.build(parts(b"new part 1", "2999-01-02T00:00:00Z"))
        self.build(parts(b"new part 1", "2999-01-02T00:00:00Z"))
        served = site / "catalogue-2026-12-12"
        self.assertEqual((served / "books.bin.000").read_bytes(), b"new part 1")
        self.assertFalse((served / "books.bin.001").exists())
        self.assertEqual(json.loads((served / "parts.json").read_text()), {})
        self.assertEqual(self.fetched, ["books.bin", "books.bin.000", "books.bin.000"])

    def test_aliases_follow_the_newest_release_and_large_files_redirect(self):
        app, older = release("v1.10.0", shelf_apk=b"apk"), release("v1.9.0")
        site = self.build(release("voices-2026-10-01", voice_gguf=BIG), app, older)
        rules = (site / "_redirects").read_text().splitlines()
        self.assertIn("/latest/* /v1.10.0/:splat 302", rules)
        path = "voices-2026-10-01/voice.gguf"
        self.assertIn(f"/{path} {downloads.DOWNLOADS}/{path} 302", rules)
        routes = json.loads((site / "_routes.json").read_text())
        self.assertIn("/v1.9.0/*", routes["exclude"])
        self.build(app)
        kept = [directory.name for directory in (self.data / "releases").iterdir()]
        self.assertEqual(kept, ["v1.10.0"])


if __name__ == "__main__":
    unittest.main()
