#!/bin/sh
# Builds the harness from an unmodified Luanti source tree.
# usage: build.sh <luanti source> <output folder>
set -eu
here=$(cd "$(dirname "$0")" && pwd)
src=$(cd "$1" && pwd)
mkdir -p "$2"
cd "$2"
irr="AnimatedMeshSceneNode AnimSpec CB3DMeshFileLoader CBillboardSceneNode CCameraSceneNode
CColorConverter CDummyTransformationSceneNode CEmptySceneNode CFileList CFileSystem
CGLTFMeshFileLoader CImage CLimitReadFile CMemoryFile CMeshCache CMeshManipulator CMeshSceneNode
CNullDriver COBJMeshFileLoader CReadFile CSceneCollisionManager CSceneManager CWriteFile
CXMeshFileLoader CZipReader HWBuffer os SkinnedMesh WeightBuffer"
case $(uname) in Darwin) platform=_IRR_OSX_PLATFORM_ ;; *) platform=_IRR_POSIX_API_ ;; esac
flags="-std=gnu++17 -O1 -w -I$src/irr/include -I$src/irr/src -I$src/lib/tiniergltf
-I$src/lib/jsoncpp -I$src/src -D$platform -DNDEBUG"
objs=""
for f in $irr; do
	[ -f "$f.o" ] || c++ $flags -c "$src/irr/src/$f.cpp" -o "$f.o"
	objs="$objs $f.o"
done
[ -f jsoncpp.o ] || c++ $flags -c "$src/lib/jsoncpp/jsoncpp.cpp" -o jsoncpp.o
[ -f base64.o ] || c++ $flags -c "$src/src/util/base64.cpp" -o base64.o
c++ $flags "$here/harness.cpp" $objs jsoncpp.o base64.o -lz -o harness
