#!/bin/bash
# Names every file in static/s/ after its content, so browsers can keep it forever.
# Run it after changing one of them.
set -euo pipefail
cd "$(dirname "$0")"

for file in $(ls static/s/* | grep -v '\.css$') static/s/*.css; do
    old=$(basename "$file")
    hash=$(sha256sum "$file" | cut -c 1-12)
    new=${old%%.*}.$hash.${old##*.}
    [ "$old" != "$new" ] || continue
    mv "$file" "static/s/$new"
    sed -i "s|\b${old//./\\.}\b|$new|g" templates/*.html static/*.html static/s/*.css
done
