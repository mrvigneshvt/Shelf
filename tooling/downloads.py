#!/usr/bin/env python3
"""Publish every release on dl.shlf.bid, the Cloudflare Pages project shelf-dl.

Pages takes files up to 25 MiB. The website database `books.bin` is released in such parts,
which `books.json` lists. A catalogue's other larger files are split here into `<file>.000`,
`<file>.001`, …; `parts.json` lists them with the size and SHA-256 of the whole file. Every other large file redirects to GitHub, as does the whole file.
"""

import argparse
import gzip
import hashlib
import json
import os
import re
import shutil
import subprocess
import urllib.request
from datetime import datetime
from pathlib import Path

REPOSITORY = "tn3w/Shelf"
RELEASES = f"https://api.github.com/repos/{REPOSITORY}/releases?per_page=100&page="
DOWNLOADS = f"https://github.com/{REPOSITORY}/releases/download"
LIMIT = 25 * 1024 * 1024
FIRST_SPLIT = "catalogue-2026-12-12"
ALIASES = {"latest": r"v\d", "catalogue": "catalogue-", "voices": "voices-"}
LAB = "lab.jsonl.gz"
BADGES = [
    "https://raw.githubusercontent.com/Kunzisoft/Github-badge/main/get-it-on-github.png",
    "https://raw.githubusercontent.com/ImranR98/Obtainium/main/assets/graphics/"
    "badge_obtainium.png",
    "https://f-droid.org/badge/get-it-on.png",
]
FUNCTION = f"""export async function onRequest({{ request, next }}) {{
  const response = await next()
  if (response.status !== 404) return response
  const path = new URL(request.url).pathname
  return Response.redirect("{DOWNLOADS}" + path, 302)
}}
"""


def fetch(url):
    request = urllib.request.Request(url, headers={"User-Agent": "shelf-downloads"})
    return urllib.request.urlopen(request, timeout=60)


def published_releases():
    releases = []
    for page in range(1, 100):
        with fetch(f"{RELEASES}{page}") as response:
            found = json.load(response)
        releases += [
            entry for entry in found if not entry["draft"] and not entry["prerelease"]
        ]
        if len(found) < 100:
            return sorted(releases, key=lambda entry: entry["published_at"], reverse=True)


def digest_of(path):
    with path.open("rb") as file:
        return "sha256:" + hashlib.file_digest(file, "sha256").hexdigest()


def is_split(tag):
    return tag.startswith("catalogue-") and tag >= FIRST_SPLIT


def download(url, target, size):
    partial = target.with_name(target.name + ".partial")
    with fetch(url) as response, partial.open("wb") as file:
        shutil.copyfileobj(response, file)
    if partial.stat().st_size != size:
        raise SystemExit(f"{url}: {partial.stat().st_size} of {size} bytes")
    partial.replace(target)


def is_changed(asset, path):
    """Whether the release replaced a file by another one of the same size."""
    updated = datetime.fromisoformat(asset.get("updated_at") or "1970-01-01T00:00:00Z")
    is_older = path.stat().st_mtime < updated.timestamp()
    return is_older and asset.get("digest") not in (None, digest_of(path))


def split(path):
    whole, parts = hashlib.sha256(), []
    with path.open("rb") as file:
        while chunk := file.read(LIMIT):
            whole.update(chunk)
            part = path.with_name(f"{path.name}.{len(parts):03}")
            part.write_bytes(chunk)
            parts.append(part.name)
    entry = {"size": path.stat().st_size, "sha256": whole.hexdigest(), "parts": parts}
    path.unlink()
    return entry


def mirror(release, directory):
    """Download what Pages can serve; returns the files that stay on GitHub."""
    directory.mkdir(parents=True, exist_ok=True)
    index = directory / "parts.json"
    listed = json.loads(index.read_text()) if index.exists() else {}
    names = {asset["name"] for asset in release["assets"]}
    for name in listed.keys() - names:
        for part in listed.pop(name)["parts"]:
            (directory / part).unlink(missing_ok=True)
        index.write_text(json.dumps(listed, indent=2) + "\n")
    large = []
    for asset in release["assets"]:
        name, size = asset["name"], asset["size"]
        path = directory / name
        if size > LIMIT:
            large.append(name)
        if size > LIMIT and not is_split(release["tag_name"]):
            continue
        if listed.get(name, {}).get("size") == size:
            continue
        if not path.exists() or path.stat().st_size != size or is_changed(asset, path):
            download(asset["browser_download_url"], path, size)
        if size > LIMIT:
            listed[name] = split(path)
            index.write_text(json.dumps(listed, indent=2) + "\n")
    return large


def keep_lab(lab, directory):
    target = directory / LAB
    if target.exists() or not lab.exists():
        return
    partial = target.with_name(target.name + ".partial")
    with lab.open("rb") as source, gzip.open(partial, "wb") as packed:
        shutil.copyfileobj(source, packed)
    partial.replace(target)


def newest(tags, pattern):
    return next((tag for tag in tags if re.match(pattern, tag)), None)


def build(releases, data, lab):
    files, site = data / "releases", data / "site"
    tags = [release["tag_name"] for release in releases]
    large = {
        release["tag_name"]: mirror(release, files / release["tag_name"])
        for release in releases
    }
    latest = newest(tags, "catalogue-")
    if latest and is_split(latest):
        keep_lab(lab, files / latest)
    for stale in files.iterdir():
        if stale.name not in tags:
            shutil.rmtree(stale)

    badges = data / "badges"
    badges.mkdir(exist_ok=True)
    for url in BADGES:
        badge = badges / url.rsplit("/", 1)[1]
        if not badge.exists():
            with fetch(url) as response:
                badge.write_bytes(response.read())

    shutil.rmtree(site, ignore_errors=True)
    shutil.copytree(files, site, copy_function=os.link)
    shutil.copytree(badges, site / "badges" / "v2", copy_function=os.link)
    write_rules(site, tags, large)
    functions = data / "functions"
    functions.mkdir(exist_ok=True)
    (functions / "[[path]].js").write_text(FUNCTION)
    return site


def write_rules(site, tags, large):
    redirects = [
        f"/{alias}/* /{newest(tags, pattern)}/:splat 302"
        for alias, pattern in ALIASES.items()
        if newest(tags, pattern)
    ]
    redirects += [
        f"/{tag}/{name} {DOWNLOADS}/{tag}/{name} 302"
        for tag in tags
        for name in large[tag]
    ]
    redirects.append("/ https://shlf.bid/ 301")
    (site / "_redirects").write_text("\n".join(redirects) + "\n")

    ages = {f"/{tag}/*": "max-age=31536000, immutable" for tag in tags}
    ages["/badges/*"] = "max-age=86400"
    headers = [f"{path}\n  Cache-Control: public, {age}\n" for path, age in ages.items()]
    (site / "_headers").write_text("".join(headers))

    static = ["/", *(f"/{name}/*" for name in [*ALIASES, "badges", *tags])]
    routes = {"version": 1, "include": ["/*"], "exclude": static}
    (site / "_routes.json").write_text(json.dumps(routes))


def deploy(wrangler, data):
    command = [wrangler, "pages", "deploy", "site", "--project-name", "shelf-dl"]
    subprocess.run([*command, "--branch", "main"], cwd=data, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("data", type=Path)
    parser.add_argument("--lab", type=Path, default=Path("extended.jsonl"))
    parser.add_argument("--wrangler", default="wrangler")
    chosen = parser.parse_args()

    releases = published_releases()
    assets = [
        (release["tag_name"], asset["name"], asset["size"], asset["updated_at"])
        for release in releases
        for asset in release["assets"]
    ]
    script = Path(__file__).read_bytes()
    state = hashlib.sha256(script + repr(assets).encode()).hexdigest()
    done = chosen.data / "published"
    if done.exists() and done.read_text() == state:
        return
    site = build(releases, chosen.data, chosen.lab)
    count = sum(path.is_file() for path in site.rglob("*"))
    print(f"publishing {len(releases)} releases, {count} files", flush=True)
    deploy(chosen.wrangler, chosen.data)
    done.write_text(state)


if __name__ == "__main__":
    main()
