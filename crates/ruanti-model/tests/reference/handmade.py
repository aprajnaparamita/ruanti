#!/usr/bin/env python3
"""Writes the models in handmade/: small files for features that few or no real models use.

usage: handmade.py <output folder>
"""
import base64, json, math, os, struct, sys

out = sys.argv[1]
os.makedirs(out, exist_ok=True)


def save(name, data):
    with open(os.path.join(out, name), "wb") as f:
        f.write(data.encode() if isinstance(data, str) else data)


# b3d

def chunk(name, *parts):
    data = b"".join(parts)
    return name + struct.pack("<i", len(data)) + data

def f(*v): return struct.pack("<%df" % len(v), *v)
def i(*v): return struct.pack("<%di" % len(v), *v)
def s(v): return v.encode("latin-1") + b"\0"
def node(name, *children, t=(0, 0, 0), sc=(1, 1, 1), r=(1, 0, 0, 0)):
    return chunk(b"NODE", s(name), f(*t), f(*sc), f(*r), *children)
def b3d(*parts): return chunk(b"BB3D", i(1), *parts)

SQUARE = [(0, 0, 0), (0, 2, 0), (3, 2, 0), (3, 0, 1)]
TEXS = chunk(b"TEXS", s("a.png"), i(1, 2), f(0, 0, 2, 3, 0), s("light.png"), i(65536, 2), f(0, 0, 5, 5, 0))
BRUS = chunk(
    b"BRUS", i(2),
    s("plain"), f(1, 0.5, 0.25, 0.75, 0), i(1, 0), i(0, -1),
    s("lit"), f(0.2, 0.4, 0.6, 1, 0), i(1, 17), i(1, 0),
    s("none"), f(1, 1, 1, 0.5, 0), i(1, 0), i(-1, -1))

def vrts(flags, sets, size, extra):
    data = i(flags, sets, size)
    for n, p in enumerate(SQUARE):
        data += f(*p) + extra(n)
    return chunk(b"VRTS", data)

uv = lambda n: f(n * 0.25, 1 - n * 0.5)
save("brushes.b3d", b3d(TEXS, BRUS, chunk(b"WHAT", b"skipped"), node(
    "root",
    chunk(b"MESH", i(0), vrts(0, 1, 2, uv),
          chunk(b"TRIS", i(0), i(0, 1, 2)), chunk(b"TRIS", i(1), i(0, 2, 3)),
          chunk(b"TRIS", i(2)), chunk(b"TRIS", i(-1), i(1, 2, 3))),
    t=(1, 2, 3), sc=(2, 1, -1), r=(0.8, 0.6, 0, 0))))
save("colours.b3d", b3d(TEXS, BRUS, node(
    "root",
    chunk(b"MESH", i(-1), vrts(3, 2, 3, lambda n: f(0, 0.6, 0.8) + f(1, n / 3, 0, n % 2) + uv(n) + f(9) + f(7, 7, 7)),
          chunk(b"TRIS", i(0), i(0, 1, 2, 0, 2, 3)))))) 
save("odd_keys.b3d", b3d(node(
    "root",
    chunk(b"MESH", i(-1), vrts(1, 0, 0, lambda n: f(0, 0, -1)), chunk(b"TRIS", i(-1), i(0, 1, 2, 0, 2, 3))),
    # Weights that do not add up to 1, more than four, zero, and one vertex without any.
    node("a", chunk(b"BONE", i(0), f(0.5), i(1), f(2), i(2), f(0)),
         chunk(b"KEYS", i(1), i(0), f(1, 0, 0), i(-5), f(2, 0, 0), i(10), f(3, 0, 0), i(5), f(9, 9, 9), i(20), f(0, 4, 0)),
         chunk(b"KEYS", i(4), i(1), f(1, 0, 0, 0), i(20), f(0, 1, 0, 0)),
         chunk(b"KEYS", i(8), i(1), i(2), i(300)),
         t=(0, 1, 0)),
    node("b", chunk(b"BONE", i(0), f(0.25), i(1), f(0.1), i(1), f(0.2)),
         chunk(b"KEYS", i(7), i(3), f(0, 0, 1), f(1, 2, 1), f(2, 0, 0, 0), i(30), f(0, 0, 5), f(1, 1, 0.5), f(1, 1, 0, 0)),
         node("c", chunk(b"BONE", i(0), f(0.125), i(1), f(0.3)), r=(0.5, 0.5, 0.5, 0.5)),
         node("d", chunk(b"BONE", i(0), f(0.0625), i(1), f(0.4)), t=(1, 1, 1)),
         node("a", chunk(b"BONE", i(0), f(1), i(1), f(0.5)), t=(-1, 0, 1)),
         r=(0, 0, 1, 0)),
    chunk(b"ANIM", i(0, 60), f(24)))))
save("no_mesh.b3d", b3d(node("root", node("", chunk(b"KEYS", i(1), i(1), f(0, 0, 0), i(9), f(0, 5, 0))), t=(1, 1, 1))))
save("empty.b3d", b3d())
save("flat_joint.b3d", b3d(node(
    "root", chunk(b"MESH", i(-1), vrts(0, 0, 0, lambda n: b""), chunk(b"TRIS", i(-1), i(0, 1, 2))),
    node("thin", chunk(b"BONE", i(0), f(1)), chunk(b"KEYS", i(2), i(1), f(1, 1, 1), i(5), f(0, 0, 0)), sc=(1, 0, 1)))))

# x

HEAD = "xof 0303txt 0032\n"
MESH = """Mesh body {
 5; 0;0;0;, 0;2;0;, 3;2;0;, 3;0;1;, 9;9;9;;
 2; 4;0,1,2,3;, 3;0,2,3;;
 MeshNormals { 2; 0;0;-1;, 0;1;0;; 2; 4;0,0,1,1;, 3;0,0,1;; }
 MeshTextureCoords { 5; 0;0;, 0;1;, 1;1;, 1;0;, 0.5;0.5;; }
 MeshMaterialList { 2; 2; 0, 1;
  Material { 1;1;1;1;; 0; 0;0;0;; 0;0;0;; TextureFilename { "a.png"; } }
  { Named } }
 %s
}
"""
save("plain.x", HEAD + "// comment\n# another\ntemplate Frame { <3d82ab46-62da-11cf-ab39-0020af71e433> [...] }\n"
     "Header { 1; 0; 1; }\n" + MESH % "")
save("colours.x", HEAD + MESH % "MeshVertexColors { 2; 0;1;0;0;1;;, 3;0;1;0.5;0.5;; }")
FRAME = """AnimTicksPerSecond { 30; }
Frame Root {
 FrameTransformMatrix { 1,0,0,0,0,1,0,0,0,0,1,0,0,1,0,1;; }
 Frame Arm { FrameTransformMatrix { 0,1,0,0,-1,0,0,0,0,0,1,0,1,0,0,1;; }
  Frame Hand { } }
 %s
}
Frame { }
"""
SKIN = """XSkinMeshHeader { 2; 4; 2; }
 SkinWeights { "Arm"; 3; 0, 1, 2; 0.5, 1.0, 0.25; 1,0,0,0,0,1,0,0,0,0,1,0,-1,0,0,1;; }
 SkinWeights { "Ghost"; 2; 0, 3; 0.5, 1.0; 1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1;; }"""
ANIM = """AnimationSet Walk {
 Animation { { Arm }
  AnimationKey { 0; 2; 0;4;1,0,0,0;;, 10;4;0.7071,0.7071,0,0;;; }
  AnimationKey { 1; 2; 0;3;1,1,1;;, 20;3;2,1,0.5;;; }
  AnimationKey { 2; 3; 0;3;0,0,0;;, 5;3;0,1,0;;, 20;3;4,1,0;;; }
 }
 Animation Second { AnimationOptions { 1; 0; }
  AnimationKey { 4; 2; 0;16;1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1;;, 8;16;0,0,2,0,0,2,0,0,-2,0,0,0,1,2,3,1;;; }
  { Hand } }
 Animation { AnimationKey { 2; 1; 0;3;1,2,3;;; } }
 Animation { { Later } AnimationKey { 2; 1; 3;3;1,2,3;;; } }
}
"""
save("rigid.x", HEAD + FRAME % (MESH % "") + ANIM)
save("skinned.x", HEAD + FRAME % (MESH % SKIN) + ANIM)
save("declared.x", HEAD + """Mesh { 3; 0;0;0;, 0;1;0;, 1;0;0;; 1; 3;0,1,2;;
 DeclData { 3; 2;0;3;0;, 1;0;5;0;, 4;0;10;0;; 18;
 0,0,3212836864,0,1065353216,7, 0,0,3212836864,1056964608,0,7, 0,3212836864,0,1065353216,1065353216,7; }
 VertexDuplicationIndices { 3; 3; 0,1,2; } }
""")
save("cut_short.x", HEAD + MESH % "" + "Unknown { { }")
save("truncated.x", HEAD + FRAME.split("%s")[0] + "Mesh { 500000; 0;0;")
save("compressed.x", "xof 0303tzip0032" + "x" * 40)


class Bin:
    """Binary tokens. Numbers come in lists, as exporters write them."""
    def __init__(self, wide): self.wide, self.data = wide, b"xof 0303bin " + (b"0064" if wide else b"0032")
    def name(self, v): self.data += struct.pack("<HI", 1, len(v)) + v.encode(); return self
    def string(self, v): self.data += struct.pack("<HI", 2, len(v)) + v.encode() + struct.pack("<H", 0x14); return self
    def tok(self, t): self.data += struct.pack("<H", t); return self
    def ints(self, *v): self.data += struct.pack("<HI%dI" % len(v), 6, len(v), *v); return self
    def floats(self, *v): self.data += struct.pack("<HI%d%s" % (len(v), "d" if self.wide else "f"), 7, len(v), *v); return self
    def open(self, n): return self.name(n).tok(0x0a)
    def close(self): return self.tok(0x0b)

for wide in (False, True):
    b = Bin(wide)
    b.tok(0x1f).name("Thing").tok(0x0a).tok(5)
    b.data += bytes(range(16))
    b.tok(0x29).name("n").tok(0x14).close()
    b.name("Frame").open("Bone").open("FrameTransformMatrix").floats(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 2, 0, 1).close()
    b.open("Mesh").ints(4).floats(*[c for p in SQUARE for c in p]).ints(2, 3, 0, 1, 2, 3, 0, 2, 3)
    b.open("MeshTextureCoords").ints(4).floats(0, 0, 0, 1, 1, 1, 1, 0).close()
    if not wide:
        b.open("SkinWeights").string("Bone").ints(2, 0, 1).floats(1, 0.5, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1).close()
    b.close().close()
    b.open("AnimationSet").open("Animation").tok(0x0a).name("Bone").close()
    b.open("AnimationKey").ints(2, 2, 0, 3).floats(0, 0, 0).ints(12, 3).floats(5, 0, 0).close().close().close()
    # Luanti takes a token that ends with the file for the end itself.
    save("binary%d.x" % (64 if wide else 32), b.data + b"\0\0")

# obj

save("features.obj", """# comment
mtllib none.mtl
v 0 0 0
v 0 1 0
  v 1 1 0 1.0
v 1 0 .5e0
v -2 -2 -2
vt 0 0
vt 0 1 0
vt 1 1
vn 0 0 -1
o thing
f 1/1/1 2/2/1 3/3/1 4
g first
usemtl one
f -5//-1 -4//-1 -3//-1
f 1 1 2
usemtl two
f 1/9/9 2/1 3/2
g
f 2 3 4
g first second
f 5 4 3 2 1
s off
usemtl
f 1/1/1 4/2/1 3/3/1
f 1/1/1 4/2/1 3/3/1 trash5
""")
save("carriage_returns.obj", "v 0 0 0\rv 0 1 0\rv 1 1 0\rf 1 2 3\r")
save("short_lines.obj", "v 0 0 0\rv 0 1\rv 9 9 9\rv 0x10 1 nan\rv 1 1 0\rf 1 2 3 4\rg\rusemtl a\rf 1 2 4")
save("first_line_blank.obj", " v 5 5 5\nv 0 0 0\nv 0 1 0\nv 1 1 0\nf 1 2 3")
save("no_faces.obj", "v 0 0 0\n")
save("two_corners.obj", "v 0 0 0\nv 1 1 1\nf 1 2\n")
save("missing_vertex.obj", "v 0 0 0\nf 1 2 3\n")

# glTF


class Gltf:
    def __init__(self):
        self.data = b""
        self.doc = {"asset": {"version": "2.0"}, "bufferViews": [], "accessors": []}

    def view(self, data, **more):
        self.data += bytes(-len(self.data) % 4)
        self.doc["bufferViews"].append({"buffer": 0, "byteOffset": len(self.data), "byteLength": len(data), **more})
        self.data += data
        return len(self.doc["bufferViews"]) - 1

    def acc(self, kind, fmt, values, **more):
        code = {"b": 5120, "B": 5121, "h": 5122, "H": 5123, "I": 5125, "f": 5126}[fmt]
        width = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}[kind]
        view = self.view(struct.pack("<%d%s" % (len(values), fmt), *values))
        self.doc["accessors"].append({"bufferView": view, "componentType": code, "type": kind, "count": len(values) // width, **more})
        return len(self.doc["accessors"]) - 1

    def raw_acc(self, **a):
        self.doc["accessors"].append(a)
        return len(self.doc["accessors"]) - 1

    def text(self):
        uri = "data:application/octet-stream;base64," + base64.b64encode(self.data).decode()
        return json.dumps({**self.doc, "buffers": [{"byteLength": len(self.data), "uri": uri}]}, indent=1)

    def glb(self):
        text = json.dumps({**self.doc, "buffers": [{"byteLength": len(self.data)}]}).encode()
        text += b" " * (-len(text) % 4)
        data = self.data + bytes(-len(self.data) % 4)
        body = struct.pack("<II", len(text), 0x4E4F534A) + text + struct.pack("<II", len(data), 0x004E4942) + data
        body += struct.pack("<II", 4, 0x12345678) + b"more"
        return b"glTF" + struct.pack("<II", 2, 12 + len(body)) + body


def tracks():
    g = Gltf()
    pos = g.acc("VEC3", "f", [c for p in SQUARE for c in p])
    nor = g.acc("VEC3", "f", [0, 0, 1] * 4)
    uv8 = g.acc("VEC2", "B", [0, 0, 0, 255, 255, 255, 128, 0], normalized=True)
    idx = g.acc("SCALAR", "B", [0, 1, 2, 0, 2, 3])
    joints = g.acc("VEC4", "B", [0, 1, 0, 0] * 4)
    weights = g.acc("VEC4", "H", [65535, 0, 0, 0, 30000, 35535, 0, 0, 0, 65535, 0, 0, 0, 0, 0, 0], normalized=True)
    joints2 = g.acc("VEC4", "H", [1, 1, 1, 0] * 4)
    weights2 = g.acc("VEC4", "f", [0.1, 0.2, 0, -1] * 4)
    bind = g.acc("MAT4", "f", [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, -1, -2, 1])
    t2 = g.acc("SCALAR", "f", [0.5, 2])
    t3 = g.acc("SCALAR", "f", [0, 1, 1.5])
    rot = g.acc("VEC4", "f", [0, 0, 0, 1, 0.6, 0, 0.8, 0, 0, 0.7071068, 0, -0.7071068])
    mov = g.acc("VEC3", "f", [0, 1, 2, 3, 1, -2])
    big = g.acc("VEC3", "f", [1, 1, 1, 2, 0.5, 1, 1, 1, 3])
    g.doc["skins"] = [{"joints": [3, 1], "inverseBindMatrices": bind}]
    g.doc["textures"] = [{}, {"sampler": 0}]
    g.doc["samplers"] = [{"wrapS": 33071, "wrapT": 33648}]
    g.doc["materials"] = [{}, {"pbrMetallicRoughness": {"baseColorTexture": {"index": 1}}}]
    skinned = {"POSITION": pos, "NORMAL": nor, "TEXCOORD_0": uv8, "JOINTS_0": joints, "WEIGHTS_0": weights,
               "JOINTS_1": joints2, "WEIGHTS_1": weights2}
    g.doc["meshes"] = [
        {"primitives": [{"attributes": skinned, "indices": idx, "material": 1}]},
        {"primitives": [{"attributes": {"POSITION": pos}, "indices": idx, "material": 0},
                        {"attributes": {"POSITION": pos}, "mode": 1},
                        {"attributes": {"POSITION": pos, "NORMAL": nor}, "indices": idx}]}]
    g.doc["nodes"] = [
        {"name": "body", "mesh": 0, "skin": 0, "translation": [50, 50, 50]},
        {"name": "arm", "translation": [0, 1, 2], "rotation": [0, 0.6, 0, 0.8]},
        {"name": "hat", "mesh": 1, "matrix": [0, 1, 0, 0, -1, 0, 0, 0, 0, 0, 2, 0, 1, 2, 3, 1]},
        {"children": [1, 2, 4], "scale": [1, 2, 1]},
        {"name": "wing", "mesh": 1, "scale": [-1, 1, 1]}]
    g.doc["animations"] = [
        {"name": "wave", "samplers": [{"input": t3, "output": rot}, {"input": t2, "output": mov, "interpolation": "STEP"}],
         "channels": [{"sampler": 1, "target": {"node": 1, "path": "translation"}},
                      {"sampler": 0, "target": {"node": 1, "path": "rotation"}},
                      {"sampler": 0, "target": {"path": "rotation"}},
                      {"sampler": 1, "target": {"node": 2, "path": "translation"}}]},
        {"name": "grow", "samplers": [{"input": t3, "output": big}, {"input": t2, "output": mov}],
         "channels": [{"sampler": 0, "target": {"node": 4, "path": "scale"}},
                      {"sampler": 1, "target": {"node": 1, "path": "translation"}},
                      {"sampler": 0, "target": {"node": 1, "path": "translation"}}]},
        {"samplers": [{"input": t2, "output": mov}], "channels": [{"sampler": 0, "target": {"node": 3, "path": "translation"}}]}]
    return g


save("tracks.gltf", "// comments are allowed\n" + tracks().text().rstrip()[:-1] + ",}\n trailing")
save("tracks.glb", tracks().glb())

g = Gltf()
packed = b"".join(f(*p) + f(k * 0.5, 0.25) for k, p in enumerate(SQUARE[:3]))
v = g.view(packed, byteStride=20)
six = g.raw_acc(bufferView=v, componentType=5126, type="VEC3", count=3,
                sparse={"count": 1, "indices": {"bufferView": g.view(struct.pack("<H", 2)), "componentType": 5123},
                        "values": {"bufferView": g.view(f(7, 8, 9))}})
tc = g.raw_acc(bufferView=v, byteOffset=12, componentType=5126, type="VEC2", count=3)
zero = g.raw_acc(componentType=5126, type="VEC3", count=3)
g.doc["meshes"] = [{"primitives": [{"attributes": {"POSITION": six, "TEXCOORD_0": tc, "NORMAL": zero}}]}]
g.doc["nodes"] = [{"mesh": 0}]
save("sparse.gltf", g.text())

g = Gltf()
p = g.acc("VEC3", "f", [0, 0, 0, 0, 1, 0, 1, 0, 0])
t = g.acc("SCALAR", "f", [0, 1])
r = g.acc("VEC3", "f", [0] * 18)
g.doc["meshes"] = [{"primitives": [{"attributes": {"POSITION": p}}]}]
g.doc["nodes"] = [{"mesh": 0}]
g.doc["animations"] = [{"samplers": [{"input": t, "output": r, "interpolation": "CUBICSPLINE"}],
                        "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}]}]
save("cubic.gltf", g.text())
del g.doc["animations"]
save("needs_extension.gltf", json.dumps({**json.loads(g.text()), "extensionsRequired": ["KHR_x"]}))
g.doc["nodes"] = [{"mesh": 0, "children": [1]}, {"children": [0]}]
save("loop.gltf", g.text())
g.doc["nodes"] = [{"mesh": 0}]
i8 = g.acc("SCALAR", "I", [0, 1, 3])
g.doc["meshes"] = [{"primitives": [{"attributes": {"POSITION": p}, "indices": i8}]}]
save("index_too_large.gltf", g.text())
