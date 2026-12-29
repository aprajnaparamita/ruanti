#!/bin/sh
# Lists every model of Mineclonia and of Luanti's devtest game for the harness.
# usage: list.sh <mineclonia> <luanti source>
list() {
	(cd "$2" && find . -type f \( -name '*.b3d' -o -name '*.x' -o -name '*.obj' \
		-o -name '*.gltf' -o -name '*.glb' \) | LC_ALL=C sort) |
		while read -r f; do printf '%s/%s\t%s/%s\n' "$1" "${f#./}" "$2" "${f#./}"; done
}
list mineclonia "$1"
list devtest "$2/games/devtest"
list handmade "$(cd "$(dirname "$0")" && pwd)/handmade"
