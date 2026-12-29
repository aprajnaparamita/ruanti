#!/bin/bash
# A copy of the sources to work in, for a change that must not break the tree while it grows.
#
#   side-tree.sh new <name>     copy the crates as they are now to .run/side/<name>
#   side-tree.sh changes <name> list what the copy changed since
#   side-tree.sh merge <name>   say what bringing the changes back would do
#   side-tree.sh merge <name> --apply
#                               do it: files that only the copy changed are taken as they are,
#                               files that both changed are merged line by line; a file whose
#                               changes collide is left alone, and the attempt is written to
#                               .run/side/<name>.merge/ to finish by hand
#
# In the copy, ./cargo.sh runs cargo with the copy's own target directory while holding the
# build lock of this tree, so that the machine still compiles one thing at a time.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
[ $# -ge 2 ] || { sed -n '2,15s/^# \{0,1\}//p' "$0" >&2; exit 2; }
CMD="$1" NAME="$2" APPLY="${3:-}"
case "$NAME" in *[!a-z0-9-]* | "") echo "name: small letters, digits and - only" >&2; exit 2 ;; esac
SIDE="$ROOT/.run/side/$NAME"
BASE="$ROOT/.run/side/$NAME.base"
# What a copy holds. Everything else it reaches through links, and must not change.
PARTS=(crates Cargo.toml Cargo.lock)

case "$CMD" in
  new)
    [ ! -e "$SIDE" ] || { echo "$SIDE is there already" >&2; exit 1; }
    mkdir -p "$SIDE" "$BASE" "$SIDE/.run"
    for part in "${PARTS[@]}"; do
      cp -R "$ROOT/$part" "$SIDE/$part"
      cp -R "$ROOT/$part" "$BASE/$part"
    done
    # Tests read reference files, fonts and recordings from beside the crates.
    ln -s "$ROOT/.ref" "$SIDE/.ref"
    ln -s "$ROOT/assets" "$SIDE/assets"
    for entry in "$ROOT"/.run/*; do
      case "$(basename "$entry")" in side) ;; *) ln -s "$entry" "$SIDE/.run/" ;; esac
    done
    cat > "$SIDE/cargo.sh" <<EOF
#!/bin/sh
# Runs cargo in this copy while holding the build lock of the tree it was copied from.
RUANTI_BUILD_LOCK="$ROOT/target/.client-build.lock" exec "$SIDE/crates/ruanti-client/tools/cargo-one.sh" "\$@"
EOF
    chmod +x "$SIDE/cargo.sh"
    echo "$SIDE"
    ;;
  changes | merge)
    [ -d "$SIDE" ] && [ -d "$BASE" ] || { echo "no copy named $NAME" >&2; exit 1; }
    conflicts=0
    while IFS= read -r file; do
      side="$SIDE/$file" base="$BASE/$file" main="$ROOT/$file"
      if [ ! -e "$side" ]; then
        # Not in the copy's start either: new here since then, nothing to bring back.
        if [ -e "$base" ]; then echo "removed in the copy, left alone here: $file"; fi
        continue
      fi
      if [ -e "$base" ] && cmp -s "$side" "$base"; then continue; fi
      if [ "$CMD" = changes ]; then
        if [ -e "$base" ]; then echo "changed: $file"; else echo "new: $file"; fi
        continue
      fi
      if [ -e "$main" ] && cmp -s "$main" "$side"; then continue; fi
      if { [ ! -e "$main" ] && [ ! -e "$base" ]; } || { [ -e "$main" ] && [ -e "$base" ] && cmp -s "$main" "$base"; }; then
        echo "take: $file"
        if [ "$APPLY" = --apply ]; then mkdir -p "$(dirname "$main")" && cp "$side" "$main"; fi
        continue
      fi
      if [ ! -e "$main" ] || [ ! -e "$base" ]; then
        echo "COLLIDES (new on one side, changed or gone on the other): $file"
        conflicts=$((conflicts + 1))
        continue
      fi
      out="$ROOT/.run/side/$NAME.merge/$file"
      mkdir -p "$(dirname "$out")"
      # Not diff3: the one of macOS loses lines without a word when both sides add next to
      # each other.
      if git merge-file -p "$main" "$base" "$side" > "$out"; then
        echo "merge: $file"
        if [ "$APPLY" = --apply ]; then cp "$out" "$main"; fi
        rm -f "$out"
      else
        echo "COLLIDES (see $out): $file"
        conflicts=$((conflicts + 1))
      fi
    done < <(cd "$ROOT" && { find "${PARTS[@]}" -type f; cd "$SIDE" && find "${PARTS[@]}" -type f; } | sort -u)
    [ "$conflicts" -eq 0 ] || { echo "$conflicts files collide" >&2; exit 1; }
    ;;
  *) exit 2 ;;
esac
