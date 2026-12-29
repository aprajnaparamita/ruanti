#!/bin/sh
# Builds harness.cpp against Luanti 5.17.0.
#
# usage: build.sh <luanti source> <finished build of the same version> <output folder>
#
# Only reads the first two. The mesh code is compiled again from the source, without fused
# multiply-add, so that results do not depend on the processor; the rest comes from the build.
#
# If the build has local changes, symbols can be missing; put stubs into $EXTRA_OBJECTS.
#
# Afterwards, to renew the test data:  <output folder>/harness ../data/reference.bin 12 1 200
set -eu
src=$1 build=$2 out=$3
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$out"
flags=$(sed -n 's/^CXX_INCLUDES = //p' "$build/src/CMakeFiles/luanti.dir/flags.make" |
	sed "s#-I[^ ]*/luanti/src#-I$src/src#g; s#-I[^ ]*/luanti/irr#-I$src/irr#g; s#-I[^ ]*/luanti/lib#-I$src/lib#g")
c="c++ -std=gnu++17 -O2 -DNDEBUG -DMT_BUILDTARGET=1 -DUSE_CMAKE_CONFIG_H -ffp-contract=off -w"
c="$c -I$build/src $flags"
objects=""
for f in src/client/content_mapblock src/client/mapblock_mesh src/client/meshgen/collector \
	src/client/mesh src/light src/mapnode src/nodedef src/tileanimation irr/src/CMeshManipulator; do
	o="$out/$(basename $f).o"
	[ -e "$o" ] || $c -c "$src/$f.cpp" -o "$o"
	objects="$objects $o"
done
$c -c "$here/harness.cpp" -o "$out/harness.o"
# Everything else, without the files compiled above.
find "$build/src/CMakeFiles" -name '*.cpp.o' |
	grep -Ev '/(main|content_mapblock|mapblock_mesh|collector|mesh|light|mapnode|nodedef|tileanimation|node_visuals|wieldmesh|item_visuals_manager)\.cpp\.o$' |
	grep -v 'luantiserver\|unittest\|catch' > "$out/objects.txt"
rm -f "$out/rest.a"
libtool -static -o "$out/rest.a" -filelist "$out/objects.txt" 2>/dev/null
libs=$(sed 's/.* -o [^ ]*//' "$build/src/CMakeFiles/luanti.dir/link.txt" | sed "s# \.\./# $build/#g")
c++ -o "$out/harness" "$out/harness.o" $objects ${EXTRA_OBJECTS:-} "$out/rest.a" $libs -Wl,-undefined,dynamic_lookup
