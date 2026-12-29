#!/bin/sh
# Builds the harnesses against Luanti 5.17.0.
#
# usage: build.sh <luanti source> <finished build of the same version> <output folder>
#
# Only reads the first two. The code under test is compiled again from the source, without
# fused multiply-add, so that results do not depend on the processor; everything else comes
# from the build.
#
# If the build has local changes, symbols can be missing; put stubs into $EXTRA_OBJECTS.
#
# Afterwards, to renew the test data:
#   <output folder>/sky ../data
#   TEXTURES=<luanti source>/textures/base/pack <output folder>/world ../data
set -eu
src=$1 build=$2 out=$3
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$out"
flags=$(sed -n 's/^CXX_INCLUDES = //p' "$build/src/CMakeFiles/luanti.dir/flags.make" |
	sed "s#-I[^ ]*/luanti/src#-I$src/src#g; s#-I[^ ]*/luanti/irr#-I$src/irr#g; s#-I[^ ]*/luanti/lib#-I$src/lib#g")
c="c++ -std=gnu++17 -O2 -DNDEBUG -DMT_BUILDTARGET=1 -DUSE_CMAKE_CONFIG_H -ffp-contract=off -w"
c="$c -I$build/src $flags -I$src/irr/src"
find "$build/src/CMakeFiles" "$build/irr" -name '*.cpp.o' | grep -v 'luantiserver\|unittest\|catch\|/main\.cpp' |
	grep -Ev '/(sky|clouds|noise|light|mapnode)\.cpp\.o$' | sort -u > "$out/objects.txt"
rm -f "$out/rest.a"
libtool -static -o "$out/rest.a" -filelist "$out/objects.txt" 2>/dev/null
libs=$(sed 's/.* -o [^ ]*//' "$build/src/CMakeFiles/luanti.dir/link.txt" | sed "s# \.\./# $build/#g")
objects=""
for f in client/sky client/clouds noise light mapnode; do
	o="$out/$(basename $f).o"
	$c -c "$src/src/$f.cpp" -o "$o"
	objects="$objects $o"
done
sed -n '/^static bool getVisibleBrightness/,/^}/p;/^int ClientMap::getBackgroundBrightness/,/^}/p' \
	"$src/src/client/clientmap.cpp" | sed 's/ClientMap::/TestedMap::/' > "$out/brightness.inc"
for f in sky world; do
	$c -I"$out" -c "$here/$f.cpp" -o "$out/harness_$f.o"
	c++ -o "$out/$f" "$out/harness_$f.o" $objects ${EXTRA_OBJECTS:-} "$out/rest.a" $libs \
		-Wl,-undefined,dynamic_lookup
done
