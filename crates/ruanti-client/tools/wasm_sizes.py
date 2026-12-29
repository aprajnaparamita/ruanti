#!/usr/bin/env python3
"""Where the bytes of a wasm file go: code size per crate, from the name section.

    wasm_sizes.py <file.wasm> [rows]

Needs a build that still has function names (not stripped).
"""
import re
import sys
from collections import Counter


def leb(buf, pos):
    result = shift = 0
    while True:
        byte = buf[pos]
        pos += 1
        result |= (byte & 0x7F) << shift
        shift += 7
        if not byte & 0x80:
            return result, pos


def sections(buf):
    pos = 8
    while pos < len(buf):
        kind = buf[pos]
        size, pos = leb(buf, pos + 1)
        yield kind, pos, pos + size
        pos += size


def crate_of(name):
    """The crate a function belongs to: the first crate its name mentions."""
    if name.startswith("_R"):
        # rustc v0 mangling: a crate root is `C`, an optional `s<hash>_`, then `<len><name>`.
        match = re.search(r"C(?:s[0-9A-Za-z]*_)?(\d+)", name)
        if match:
            start = match.end()
            return name[start:start + int(match.group(1))]
    elif name.startswith("_ZN"):
        match = re.match(r"_ZN(\d+)", name)
        if match:
            start = match.end()
            return name[start:start + int(match.group(1))].split("..")[0].lstrip("_$<")
    else:
        # Already demangled: `<crate[hash]::path::Type as ...>::method` or `crate[hash]::path`.
        match = re.search(r"([A-Za-z_][A-Za-z0-9_]*)(\[[0-9a-f]+\])?::", name)
        if match:
            return match.group(1)
    return "(other)"


def main():
    path = sys.argv[1]
    rows = int(sys.argv[2]) if len(sys.argv) > 2 else 40
    buf = open(path, "rb").read()
    imported = 0
    bodies = []
    names = {}
    totals = Counter()
    for kind, start, end in sections(buf):
        totals[kind] += end - start
        if kind == 2:
            count, pos = leb(buf, start)
            for _ in range(count):
                for _ in range(2):
                    n, pos = leb(buf, pos)
                    pos += n
                tag = buf[pos]
                pos += 1
                if tag == 0:
                    imported += 1
                    _, pos = leb(buf, pos)
                elif tag == 1:
                    pos += 1
                    flags, pos = leb(buf, pos)
                    _, pos = leb(buf, pos)
                    if flags & 1:
                        _, pos = leb(buf, pos)
                elif tag == 2:
                    flags, pos = leb(buf, pos)
                    _, pos = leb(buf, pos)
                    if flags & 1:
                        _, pos = leb(buf, pos)
                elif tag == 3:
                    pos += 2
                else:
                    raise SystemExit(f"unknown import kind {tag}")
        elif kind == 10:
            count, pos = leb(buf, start)
            for _ in range(count):
                size, pos = leb(buf, pos)
                bodies.append(size)
                pos += size
        elif kind == 0:
            n, pos = leb(buf, start)
            if buf[pos:pos + n] == b"name":
                pos += n
                while pos < end:
                    sub = buf[pos]
                    size, pos = leb(buf, pos + 1)
                    if sub == 1:
                        count, p = leb(buf, pos)
                        for _ in range(count):
                            index, p = leb(buf, p)
                            n, p = leb(buf, p)
                            names[index] = buf[p:p + n].decode("utf-8", "replace")
                            p += n
                    pos += size
    print(f"file {len(buf)}  code {totals[10]}  data {totals[11]}  custom {totals[0]}  functions {len(bodies)}")
    if not names:
        print("no name section: build without strip to see crates")
        return
    per_crate = Counter()
    per_fn = Counter()
    for i, size in enumerate(bodies):
        name = names.get(imported + i, "(unnamed)")
        per_crate[crate_of(name)] += size
        per_fn[name] += size
    print("\ncode bytes per crate")
    for crate, size in per_crate.most_common(rows):
        print(f"{size:>10}  {crate}")
    print("\nlargest functions")
    for name, size in per_fn.most_common(15):
        print(f"{size:>10}  {name[:150]}")


main()
