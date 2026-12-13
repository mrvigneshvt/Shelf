#!/bin/bash
# Names every file in static/s/ after its content, so browsers can keep it forever.
# Run it after changing one of them. Scripts name each other, so it goes round until no
# name changes.
set -euo pipefail
cd "$(dirname "$0")"

changed=yes
while [ -n "$changed" ]; do
    changed=
    for file in $(ls static/s/* | grep -v '\.css$') static/s/*.css; do
        old=$(basename "$file")
        hash=$(sha256sum "$file" | cut -c 1-12)
        new=${old%%.*}.$hash.${old##*.}
        [ "$old" != "$new" ] || continue
        changed=yes
        mv "$file" "static/s/$new"
        sed -i "s|\b${old//./\\.}\b|$new|g" \
            templates/*.html static/*.html static/s/{*.css,[a-r]*.js,suggest.*.js}
    done
done
