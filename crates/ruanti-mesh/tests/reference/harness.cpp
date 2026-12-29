// Runs Luanti's own mesh code on random node types and scenes and writes down inputs and results
// for tests/reference.rs. See build.sh.
//
// usage: harness <output file> <scenes per settings variant> <seed> <most vertices of an item>
//        harness bench
#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <functional>
#include <iostream>
#include <map>
#include <memory>
#include <optional>
#include <set>
#include <sstream>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <variant>
#include <vector>

#define private public
#define protected public
#include "client/client.h"
#include "client/renderingengine.h"
#include "client/shader.h"
#include "client/texturesource.h"
#include "client/mesh.h"
#include "client/content_mapblock.h"
#include "client/mapblock_mesh.h"
#include "client/meshgen/collector.h"
#include "defaultsettings.h"
#include "inventory.h"
#include "itemdef.h"
#include "light.h"
#include "network/networkprotocol.h"
#include "settings.h"
#include <IMeshManipulator.h>
#include <SMesh.h>
#include <irrlicht.h>

// From here on the sources get a client that has only what they need.
#define Client FakeClient
class FakeClient;
#include "client/node_visuals.h"
#include "client/item_visuals_manager.h"
#include "client/wieldmesh.h"
#include "dummygamedef.h"

// ---- textures ----

static std::vector<std::string> g_names;
static std::map<std::string, u32> g_ids;

// "16x32_name.png", with the modifiers that cut out animation frames.
static core::dimension2du sizeOf(const std::string &name)
{
	unsigned w = 16, h = 16;
	size_t start = name.find_first_not_of("(");
	if (start != std::string::npos)
		sscanf(name.c_str() + start, "%ux%u_", &w, &h);
	size_t at;
	unsigned a, b;
	if ((at = name.find("^[verticalframe:")) != std::string::npos) {
		sscanf(name.c_str() + at, "^[verticalframe:%u:", &a);
		h /= a;
	}
	if ((at = name.find("^[sheet:")) != std::string::npos) {
		sscanf(name.c_str() + at, "^[sheet:%ux%u:", &a, &b);
		w /= a;
		h /= b;
	}
	return {w, h};
}

static u32 hashOf(const std::string &s)
{
	u32 h = 2166136261u;
	for (u8 c : s)
		h = (h ^ c) * 16777619u;
	return h;
}

struct FakeTexture : video::ITexture {
	u32 id;
	FakeTexture(const std::string &name, u32 id) :
		video::ITexture(name.c_str(), video::ETT_2D), id(id)
	{
		OriginalSize = Size = sizeOf(name);
	}
	void *lock(video::E_TEXTURE_LOCK_MODE, u32, u32, video::E_TEXTURE_LOCK_FLAGS) override
	{
		return nullptr;
	}
	void unlock() override {}
	void regenerateMipMapLevels() override {}
};

struct FakeTextures : ITextureSource {
	static inline std::vector<FakeTexture *> list; // like the names, shared by all clients
	std::map<std::string, Palette> palettes;

	u32 getTextureId(const std::string &name) override
	{
		u32 id = 0;
		getTexture(name, &id);
		return id;
	}
	std::string getTextureName(u32 id) override { return id ? g_names[id - 1] : ""; }
	video::ITexture *getTexture(u32 id) override { return id ? list[id - 1] : nullptr; }
	video::ITexture *getTexture(const std::string &name, u32 *id) override
	{
		if (name.empty()) {
			if (id)
				*id = 0;
			return nullptr;
		}
		auto it = g_ids.find(name);
		if (it == g_ids.end()) {
			g_names.push_back(name);
			it = g_ids.emplace(name, g_names.size()).first;
			list.push_back(new FakeTexture(name, it->second));
		}
		if (id)
			*id = it->second;
		return list[it->second - 1];
	}
	video::ITexture *addArrayTexture(const std::vector<std::string> &, u32 *) override
	{
		return nullptr;
	}
	bool needFilterForMesh() const override { return false; }
	Palette *getPalette(const std::string &name) override
	{
		if (name.empty())
			return nullptr;
		auto it = palettes.find(name);
		if (it == palettes.end()) {
			Palette p;
			u32 h = hashOf(name);
			for (int i = 0; i < 256; i++) {
				h = h * 1664525u + 1013904223u;
				p.emplace_back(h | 0xff000000u);
			}
			it = palettes.emplace(name, p).first;
		}
		return &it->second;
	}
	bool isKnownSourceImage(const std::string &) override { return true; }
	core::dimension2du getTextureDimensions(const std::string &name) override
	{
		return sizeOf(name);
	}
	video::SColor getTextureAverageColor(const std::string &name) override
	{
		return video::SColor(hashOf(name) | 0xff000000u);
	}
};

// ---- shaders: the id tells the material ----

struct FakeShaders : IShaderSource {
	std::map<u32, ShaderInfo> infos;
	const ShaderInfo &getShaderInfo(u32 id) override
	{
		infos[id].material = (video::E_MATERIAL_TYPE)id;
		return infos[id];
	}
	u32 getShader(const std::string &, const ShaderConstants &c, video::E_MATERIAL_TYPE,
			IShaderUniformSetterRC *) override
	{
		return 1000 + std::get<int>(c.at("MATERIAL_TYPE"));
	}
	bool supportsSampler2DArray() const override { return false; }
};

// ---- the client ----

class FakeClient : public DummyGameDef {
public:
	FakeTextures textures;
	FakeShaders shaders;
	ItemVisualsManager item_visuals;
	scene::ISceneManager *smgr = nullptr;
	std::map<std::string, scene::SMesh *> meshes;

	ITextureSource *tsrc() { return &textures; }
	ITextureSource *getTextureSource() { return &textures; }
	IShaderSource *getShaderSource() { return &shaders; }
	ItemVisualsManager *getItemVisualsManager() { return &item_visuals; }
	scene::ISceneManager *getSceneManager() { return smgr; }
	float getAnimationTime() { return 0; }
	void showUpdateProgressTexture(void *, float) {}
	scene::IMesh *getMesh(const std::string &name, bool *shared)
	{
		*shared = true;
		auto it = meshes.find(name);
		if (it == meshes.end())
			return nullptr;
		it->second->grab();
		return it->second;
	}
};

#include "client/node_visuals.cpp"
#include "client/wieldmesh.cpp"
#include "client/item_visuals_manager.cpp"

// ---- random numbers ----

static u64 g_rng = 1;
static u32 rnd(u32 n)
{
	g_rng = g_rng * 6364136223846793005ull + 1442695040888963407ull;
	return (u32)(g_rng >> 33) % n;
}
static bool chance(u32 percent) { return rnd(100) < percent; }
template <typename T, size_t N> static T pick(const T (&list)[N]) { return list[rnd(N)]; }

// ---- output ----

struct Writer {
	std::string data;
	template <typename T> void put(T v) { data.append((const char *)&v, sizeof(v)); }
	void str(const std::string &s)
	{
		put<u32>(s.size());
		data += s;
	}
	void vec(v3f v)
	{
		put(v.X);
		put(v.Y);
		put(v.Z);
	}
	void vertex(const video::S3DVertex &v)
	{
		vec(v.Pos);
		vec(v.Normal);
		put(v.TCoords.X);
		put(v.TCoords.Y);
		put<u8>(v.Color.getRed());
		put<u8>(v.Color.getGreen());
		put<u8>(v.Color.getBlue());
		put<u8>(v.Color.getAlpha());
	}
};

// ---- node types ----

static const float SCALES[] = {1, 1, 1, 1.3f, 0.7f, 2.25f};

static TileDef randomTile(const std::string &name, bool simple)
{
	static const char *SIZES[] = {"16x16_", "16x16_", "32x32_", "256x256_", "512x256_"};
	TileDef t;
	t.name = pick(SIZES) + name;
	if (simple)
		return t;
	t.backface_culling = chance(70);
	t.tileable_horizontal = chance(80);
	t.tileable_vertical = chance(80);
	if (chance(25)) {
		t.has_color = true;
		t.color = video::SColor(255, rnd(256), rnd(256), rnd(256));
	}
	if (chance(20)) {
		t.align_style = (AlignStyle)rnd(3);
		t.scale = rnd(5);
	}
	if (chance(10)) {
		t.name = "16x64_" + name;
		t.animation.type = TAT_VERTICAL_FRAMES;
		t.animation.vertical_frames.aspect_w = 16;
		t.animation.vertical_frames.aspect_h = 16;
		t.animation.vertical_frames.length = 1.0f + rnd(20) / 4.0f;
	} else if (chance(5)) {
		t.name = "64x32_" + name;
		t.animation.type = TAT_SHEET_2D;
		t.animation.sheet_2d.frames_w = 4;
		t.animation.sheet_2d.frames_h = 2;
		t.animation.sheet_2d.frame_length = 0.5f;
	}
	return t;
}

static aabb3f randomBox()
{
	// Mostly on the grid of sixteenths that mods use, and often at the faces of the node.
	auto coord = [] () -> float {
		if (chance(25))
			return chance(50) ? -BS / 2 : BS / 2;
		if (chance(5))
			return ((int)rnd(33) - 16) * BS / 16;
		return ((int)rnd(17) - 8) * BS / 16;
	};
	v3f a(coord(), coord(), coord()), b(coord(), coord(), coord());
	aabb3f box(a);
	box.addInternalPoint(b);
	return box;
}

static std::vector<aabb3f> randomBoxes(u32 max)
{
	std::vector<aabb3f> list;
	for (u32 n = rnd(max + 1); n > 0; n--)
		list.push_back(randomBox());
	return list;
}

static ContentFeatures randomNode(const std::string &name, NodeDrawType type)
{
	static const ContentParamType2 PARAM2[] = {
		CPT2_NONE, CPT2_FULL, CPT2_FACEDIR, CPT2_FACEDIR, CPT2_WALLMOUNTED, CPT2_WALLMOUNTED,
		CPT2_LEVELED, CPT2_DEGROTATE, CPT2_MESHOPTIONS, CPT2_COLOR, CPT2_COLORED_FACEDIR,
		CPT2_COLORED_WALLMOUNTED, CPT2_GLASSLIKE_LIQUID_LEVEL, CPT2_COLORED_DEGROTATE,
		CPT2_4DIR, CPT2_COLORED_4DIR,
	};
	ContentFeatures f;
	f.name = name;
	f.drawtype = type;
	f.param_type = chance(80) ? CPT_LIGHT : CPT_NONE;
	f.param_type_2 = pick(PARAM2);
	if (type == NDT_GLASSLIKE_FRAMED && chance(60))
		f.param_type_2 = CPT2_GLASSLIKE_LIQUID_LEVEL;
	if ((type == NDT_PLANTLIKE || type == NDT_PLANTLIKE_ROOTED) && chance(50))
		f.param_type_2 = chance(70) ? CPT2_MESHOPTIONS : CPT2_LEVELED;
	if (f.param_type_2 == CPT2_COLOR || f.param_type_2 == CPT2_COLORED_FACEDIR ||
			f.param_type_2 == CPT2_COLORED_WALLMOUNTED ||
			f.param_type_2 == CPT2_COLORED_DEGROTATE || f.param_type_2 == CPT2_COLORED_4DIR)
		f.palette_name = chance(80) ? "16x16_palette" + std::to_string(rnd(3)) + ".png" : "";
	f.visual_scale = pick(SCALES);
	f.waving = chance(40) ? rnd(4) : 0;
	f.light_propagates = type != NDT_NORMAL || chance(10);
	f.sunlight_propagates = f.light_propagates && chance(50);
	f.light_source = chance(20) ? rnd(15) : 0;
	f.setDefaultAlphaMode();
	if (chance(40))
		f.alpha = (AlphaMode)rnd(3);
	if (chance(30))
		f.color = video::SColor(255, rnd(256), rnd(256), rnd(256));
	// Often the same tile all around, as games do.
	bool uniform = chance(50), simple = chance(40);
	for (int i = 0; i < 6; i++) {
		f.tiledef[i] = uniform && i ? f.tiledef[0] :
				randomTile(name + std::to_string(i) + ".png", simple);
		if (chance(12))
			f.tiledef_overlay[i] = randomTile(name + "_over" + std::to_string(i) + ".png", simple);
		// A rooted plant always needs a tile here.
		if (chance(60) || type == NDT_FLOWINGLIQUID || type == NDT_PLANTLIKE_ROOTED)
			f.tiledef_special[i] = randomTile(name + "_special" + std::to_string(i) + ".png", simple);
	}
	if (chance(5))
		f.tiledef[rnd(6)].name.clear();
	if (type == NDT_RAILLIKE)
		f.groups["connect_to_raillike"] = rnd(2);
	if (type == NDT_NODEBOX) {
		auto &b = f.node_box;
		b.type = (NodeBoxType)rnd(5);
		b.fixed = randomBoxes(4);
		if (b.type == NODEBOX_LEVELED) {
			f.param_type_2 = CPT2_LEVELED;
			f.leveled = rnd(3) * 20;
			f.leveled_max = 64 + rnd(64);
		}
		if (b.type == NODEBOX_WALLMOUNTED && chance(80))
			f.param_type_2 = CPT2_WALLMOUNTED;
		b.wall_top = randomBox();
		b.wall_bottom = randomBox();
		b.wall_side = randomBox();
		if (b.type == NODEBOX_CONNECTED) {
			auto &c = b.getConnected();
			for (auto *list : {&c.connect_top, &c.connect_bottom, &c.connect_front, &c.connect_left,
					&c.connect_back, &c.connect_right, &c.disconnected_top, &c.disconnected_bottom,
					&c.disconnected_front, &c.disconnected_left, &c.disconnected_back,
					&c.disconnected_right, &c.disconnected, &c.disconnected_sides})
				*list = randomBoxes(1);
			f.connects_to = {"group:box"};
			f.connects_to.push_back("t:" + std::to_string(rnd(18)) + "_0");
		}
	}
	if (chance(50))
		f.groups["box"] = 1;
	f.connect_sides = chance(50) ? rnd(64) : 0;
	if (type == NDT_MESH)
		f.mesh = "mesh" + std::to_string(rnd(3));
	return f;
}

static void addLiquid(NodeDefManager *mgr, const std::string &name, bool lava)
{
	std::string source = "t:" + name + "_source", flowing = "t:" + name + "_flowing";
	u8 waving = lava ? 0 : 3, range = 1 + rnd(8), glow = lava ? 13 : 0;
	for (bool flows : {false, true}) {
		ContentFeatures f = randomNode(flows ? flowing : source,
				flows ? NDT_FLOWINGLIQUID : NDT_LIQUID);
		f.param_type = CPT_LIGHT;
		f.param_type_2 = flows ? CPT2_FLOWINGLIQUID : CPT2_NONE;
		f.palette_name.clear();
		f.alpha = lava ? ALPHAMODE_OPAQUE : ALPHAMODE_BLEND;
		f.waving = waving;
		f.light_source = glow;
		f.liquid_range = range;
		f.liquid_type = flows ? LIQUID_FLOWING : LIQUID_SOURCE;
		f.liquid_alternative_flowing = flowing;
		f.liquid_alternative_source = source;
		mgr->set(f.name, std::move(f));
	}
}

static scene::SMesh *randomMesh(bool normals)
{
	auto *mesh = new scene::SMesh();
	for (u32 slot = 0, n = 1 + rnd(3); slot < n; slot++) {
		auto *buf = new scene::SMeshBuffer();
		std::vector<video::S3DVertex> v;
		std::vector<u16> indices;
		auto unit = [] { return ((int)rnd(201) - 100) / 200.0f; };
		for (int i = 0; i < 6; i++) {
			v3f normal(unit(), unit(), unit());
			if (normals)
				normal.normalize();
			else
				normal = v3f();
			v.emplace_back(v3f(unit(), unit(), unit()), normal, video::SColor(0xffffffff),
					v2f(unit(), unit()));
		}
		for (int i = 0; i < 12; i++)
			indices.push_back(rnd(6));
		buf->append(v.data(), v.size(), indices.data(), indices.size());
		mesh->addMeshBuffer(buf);
		mesh->setTextureSlot(slot, slot == 2 ? 7 : slot);
		buf->drop();
	}
	mesh->recalculateBoundingBox();
	return mesh;
}

// ---- results ----

static void putLayer(Writer &w, const TileLayer &l, bool transparent)
{
	bool animated = l.material_flags & MATERIAL_FLAG_ANIMATION;
	w.str(animated ? g_names[(*l.frames)[0].texture_id - 1] :
			(l.texture_id ? g_names[l.texture_id - 1] : ""));
	w.put<u16>(animated ? l.animation_frame_count : 1);
	w.put<u16>(animated ? l.animation_frame_length_ms : 0);
	w.put<u8>(l.material_type);
	w.put<u8>(l.material_flags);
	w.put<u8>(l.scale);
	w.put<u8>(transparent);
}

static u32 g_max_vertices = 0xfffffffe;

static void putGeometry(Writer &w, const video::S3DVertex *v, u32 nv, const u16 *i, u32 ni)
{
	if (nv > g_max_vertices) {
		w.put<u32>(0xffffffff);
		return;
	}
	w.put<u32>(nv);
	for (u32 k = 0; k < nv; k++)
		w.vertex(v[k]);
	w.put<u32>(ni);
	for (u32 k = 0; k < ni; k++)
		w.put<u16>(i[k]);
}

// `node` has materials of its own.
static void putMesh(Writer &w, scene::IMesh *mesh, scene::ISceneNode *node = nullptr)
{
	u32 n = mesh ? mesh->getMeshBufferCount() : 0;
	w.put<u32>(n);
	for (u32 i = 0; i < n; i++) {
		auto *buf = mesh->getMeshBuffer(i);
		auto &mat = node ? node->getMaterial(i) : buf->getMaterial();
		auto *tex = static_cast<FakeTexture *>(mat.getTexture(0));
		w.str(tex ? g_names[tex->id - 1] : "");
		int type = (int)mat.MaterialType;
		w.put<u8>(type >= 1000 ? type - 1000 : (int)TILE_MATERIAL_BASIC);
		w.put<u8>(mat.BackfaceCulling);
		putGeometry(w, (video::S3DVertex *)buf->getVertices(), buf->getVertexCount(),
				buf->getIndices(), buf->getIndexCount());
	}
}

// ---- scenes ----

static void setLight(const float (&curve)[6])
{
	static const char *NAMES[] = {"lighting_alpha", "lighting_beta", "lighting_boost",
			"lighting_boost_center", "lighting_boost_spread"};
	for (int i = 0; i < 5; i++)
		g_settings->setFloat(NAMES[i], curve[i]);
	set_light_curve(curve[5]);
}

static const float LIGHT_CURVES[][6] = {
	{0.0f, 1.5f, 0.2f, 0.5f, 0.2f, 1.0f}, // the default
	{1.0f, 1.0f, 0.0f, 0.5f, 0.2f, 2.2f},
	{2.5f, 0.5f, 0.4f, 0.25f, 0.1f, 0.5f},
	{0.5f, 3.0f, 0.3f, 0.75f, 0.4f, 3.0f},
};

static void putScene(Writer &w, FakeClient &client, u32 side, u32 density)
{
	const NodeDefManager *ndef = client.ndef();
	v3s16 block(rnd(200) - 100, rnd(200) - 100, rnd(200) - 100);
	MeshMakeData data(ndef, side, MeshGrid{1});
	data.m_smooth_lighting = chance(75);
	data.m_enable_water_reflections = chance(30);
	data.m_enable_waving_water = chance(50);
	data.fillBlockDataBegin(block);

	std::vector<content_t> palette;
	for (int i = 0; i < 9; i++)
		palette.push_back(rnd(ndef->size()));
	// Something of the same kind next to each other matters for many drawtypes.
	palette.push_back(palette[0]);
	palette.push_back(palette[0]);
	palette.push_back(CONTENT_IGNORE);
	content_t water = ndef->getId("t:water_source"), flowing = ndef->getId("t:water_flowing");
	bool wet = chance(40);
	bool bright = chance(30);
	auto randomMapNode = [&] {
		MapNode n(CONTENT_AIR, rnd(256), 0);
		if (bright && chance(80))
			n.param1 = 0x0f | rnd(16) << 4;
		if (rnd(100) >= density)
			return n;
		n.param0 = wet && chance(60) ? (chance(50) ? water : flowing) : palette[rnd(palette.size())];
		n.param2 = chance(30) ? 0 : (chance(50) ? rnd(24) : rnd(256));
		return n;
	};

	v3s16 origin = block * MAP_BLOCKSIZE;
	auto &vm = data.m_vmanip;
	// Everything around is junk, so that a result which depends on it will not match.
	for (s32 i = 0; i < vm.m_area.getVolume(); i++) {
		vm.m_data[i] = randomMapNode();
		vm.m_flags[i] = 0;
	}
	bool crack = chance(30);
	v3s16 crack_at(rnd(side), rnd(side), rnd(side));
	if (crack)
		data.setCrack(0, origin + crack_at);

	w.put(block.X);
	w.put(block.Y);
	w.put(block.Z);
	w.put<u8>(side);
	w.put<u8>(data.m_smooth_lighting | data.m_enable_water_reflections << 1 |
			data.m_enable_waving_water << 2 | crack << 3);
	w.put<u8>(crack_at.X);
	w.put<u8>(crack_at.Y);
	w.put<u8>(crack_at.Z);
	s16 s = side;
	for (s16 z = -1; z <= s; z++)
	for (s16 y = -1; y <= s + 1; y++)
	for (s16 x = -1; x <= s; x++) {
		MapNode n = vm.getNodeNoEx(origin + v3s16(x, y, z));
		w.put<u16>(n.param0);
		w.put<u8>(n.param1);
		w.put<u8>(n.param2);
	}

	MeshCollector out(v3f((side * 0.5f - 0.5f) * BS), v3f());
	MapblockMeshGenerator(&data, &out).generate();
	w.put<u8>(get_solid_sides(&data));
	w.put<f32>(std::sqrt(out.m_bounding_radius_sq));

	std::vector<MeshTriangle> triangles;
	std::vector<scene::SMeshBuffer *> transparent;
	for (auto &list : out.prebuffers) {
		w.put<u32>(list.size());
		for (auto &p : list) {
			p.applyTileColor();
			putLayer(w, p.layer, p.layer.isTransparent());
			putGeometry(w, p.vertices.data(), p.vertices.size(), p.indices.data(), p.indices.size());
			if (!p.layer.isTransparent())
				continue;
			auto *buf = new scene::SMeshBuffer();
			buf->append(p.vertices.data(), p.vertices.size(), nullptr, 0);
			transparent.push_back(buf);
			MeshTriangle t;
			t.buffer = buf;
			for (u32 i = 0; i < p.indices.size(); i += 3) {
				t.p1 = p.indices[i];
				t.p2 = p.indices[i + 1];
				t.p3 = p.indices[i + 2];
				t.updateAttributes();
				triangles.push_back(t);
			}
		}
	}

	MapBlockBspTree tree;
	tree.buildTree(&triangles, side);
	for (int i = 0; i < 2; i++) {
		auto unit = [&] { return ((int)rnd(4001) - 2000) / 100.0f * side / 4; };
		v3f camera(unit(), unit(), unit());
		std::vector<s32> order;
		if (!triangles.empty())
			tree.traverse(camera, order);
		w.vec(camera);
		w.put<u32>(order.size());
		for (s32 t : order)
			w.put<u32>(t);
	}
	for (auto *b : transparent)
		b->drop();
}

// ---- items ----

static ItemDefinition randomItem(const std::string &name, bool is_node)
{
	static const char *IMAGES[] = {"16x16_", "32x32_", "16x32_", "20x13_", "8x8_"};
	ItemDefinition d;
	d.type = is_node ? ITEM_NODE : (chance(50) ? ITEM_TOOL : ITEM_CRAFT);
	d.name = name;
	auto image = [&] (const char *kind) {
		ItemImageDef i;
		i.name = std::string(pick(IMAGES)) + kind + std::to_string(rnd(1000)) + ".png";
		if (chance(20)) {
			i.name = "16x48_" + i.name;
			i.animation.type = TAT_VERTICAL_FRAMES;
			i.animation.vertical_frames.aspect_w = 16;
			i.animation.vertical_frames.aspect_h = 16;
			i.animation.vertical_frames.length = 1.5f;
		}
		return i;
	};
	if (chance(is_node ? 10 : 90))
		d.inventory_image = image("inv");
	if (chance(20))
		d.inventory_overlay = image("invover");
	if (chance(is_node ? 10 : 30))
		d.wield_image = image("wield");
	if (chance(20))
		d.wield_overlay = image("wieldover");
	if (chance(30))
		d.color = video::SColor(255, rnd(256), rnd(256), rnd(256));
	if (chance(30))
		d.palette_image = "16x16_palette1.png";
	d.wield_scale = v3f(pick(SCALES), pick(SCALES), pick(SCALES));
	if (chance(30))
		d.place_param2 = rnd(256);
	return d;
}

static void items(Writer &w, FakeClient &client, WieldMeshSceneNode *wield)
{
	auto *idef = static_cast<IWritableItemDefManager *>(client.getItemDefManager());
	std::vector<std::string> names;
	client.getWritableNodeDefManager()->applyFunction([&] (const ContentFeatures &f) {
		if (f.name.rfind("t:", 0) == 0)
			names.push_back(f.name);
	});
	for (auto &name : names)
		idef->registerItem(randomItem(name, true));
	for (int i = 0; i < 30; i++) {
		names.push_back("i:" + std::to_string(i));
		idef->registerItem(randomItem(names.back(), false));
	}
	std::ostringstream os(std::ios::binary);
	idef->serialize(os, LATEST_PROTOCOL_VERSION);
	w.str(os.str());

	names.insert(names.end(), {"nothing:known", "", "air"});
	w.put<u32>(names.size());
	for (auto &name : names) {
		ItemStack stack(name, 1, 0, idef);
		if (chance(15))
			stack.metadata.setString("color", chance(50) ? "#1a2B3c" : "orange");
		if (chance(20))
			stack.metadata.setString("palette_index", std::to_string(rnd(300)));
		if (chance(5))
			stack.metadata.setString("inventory_image", "16x16_metainv.png");
		if (chance(5))
			stack.metadata.setString("inventory_overlay", "16x16_metaover.png");
		if (chance(5))
			stack.metadata.setString("wield_image", "16x16_metawield.png");
		if (chance(5))
			stack.metadata.setString("wield_scale", chance(50) ? "(1.5,2,0.5)" : "1.5 2 0.5");
		if (stack.empty())
			stack.metadata.clear(); // would not be written
		std::ostringstream text(std::ios::binary);
		stack.serialize(text);
		w.str(text.str());

		// As in drawItemStack.
		ItemMesh *mesh = client.item_visuals.getItemMesh(stack, &client);
		video::SColor base = client.item_visuals.getItemstackColor(stack, &client);
		u32 n = mesh->mesh ? mesh->mesh->getMeshBufferCount() : 0;
		for (u32 i = 0; i < n; i++) {
			video::SColor c = base;
			mesh->buffer_info[i].applyOverride(c);
			auto *buf = mesh->mesh->getMeshBuffer(i);
			if (mesh->needs_shading) {
				v3f dir(-0.6f, -1.2f, 0.4f);
				dir.normalize();
				dir *= 0.7f;
				colorizeMeshBuffer(buf, c, 0.5f, dir);
			} else {
				setMeshBufferColor(buf, c);
			}
		}
		putMesh(w, mesh->mesh);

		for (bool use_wield_image : {true, false}) {
			wield->setItem(stack, &client, use_wield_image);
			w.vec(wield->m_meshnode->getScale());
			putMesh(w, wield->m_meshnode->getMesh(), wield->m_meshnode);
		}
	}
}

// ---- main ----

static void loadVisuals(FakeClient &client, const std::string &defs, const TextureSettings &set)
{
	auto *ndef = client.getWritableNodeDefManager();
	std::istringstream is(defs, std::ios::binary);
	ndef->deSerialize(is, LATEST_PROTOCOL_VERSION);
	PreLoadedTextures pool;
	ndef->applyFunction([&] (ContentFeatures &f) {
		f.visuals = std::make_unique<NodeVisuals>();
		f.visuals->updateTextures(f, &client.textures, &client.shaders, &client, &pool, set);
		if (f.drawtype == NDT_MESH)
			f.visuals->updateMesh(f.mesh, f.visual_scale, &client, set);
	});
}

// The same terrain as in examples/bench.rs.
static void bench(scene::ISceneManager *smgr)
{
	DummyGameDef server;
	auto *mgr = server.getWritableNodeDefManager();
	for (const char *name : {"stone", "dirt", "grass"}) {
		ContentFeatures f;
		f.name = name;
		f.alpha = ALPHAMODE_OPAQUE;
		for (auto &t : f.tiledef)
			t.name = std::string("16x16_") + name + ".png";
		mgr->set(name, std::move(f));
	}
	std::ostringstream os(std::ios::binary);
	mgr->serialize(os, LATEST_PROTOCOL_VERSION);
	FakeClient client;
	client.smgr = smgr;
	TextureSettings set{LEAVES_FANCY, WORLDALIGN_ENABLE, AUTOSCALE_DISABLE, 192, true, false, true};
	loadVisuals(client, os.str(), set);
	const auto *ndef = client.ndef();
	content_t stone = ndef->getId("stone"), dirt = ndef->getId("dirt"), grass = ndef->getId("grass");

	MeshMakeData data(ndef, 16, MeshGrid{1});
	data.m_smooth_lighting = true;
	data.fillBlockDataBegin({0, 0, 0});
	auto &a = data.m_vmanip.m_area;
	for (s16 z = a.MinEdge.Z; z <= a.MaxEdge.Z; z++)
	for (s16 y = a.MinEdge.Y; y <= a.MaxEdge.Y; y++)
	for (s16 x = a.MinEdge.X; x <= a.MaxEdge.X; x++) {
		int height = (int)std::floor(8.0 + 3.0 * std::sin(x * 0.4) + 3.0 * std::cos(z * 0.3));
		MapNode n(CONTENT_AIR, 0x0f, 0);
		if (y <= height)
			n = MapNode(y == height ? grass : (y > height - 3 ? dirt : stone), 0, 0);
		data.m_vmanip.setNode({x, y, z}, n);
	}
	double best = 1e9;
	size_t vertices = 0;
	for (int i = 0; i < 300; i++) {
		auto start = std::chrono::steady_clock::now();
		MeshCollector out(v3f(75), v3f());
		MapblockMeshGenerator(&data, &out).generate();
		std::chrono::duration<double, std::micro> t = std::chrono::steady_clock::now() - start;
		best = std::min(best, t.count());
		vertices = 0;
		for (auto &p : out.prebuffers[0])
			vertices += p.vertices.size();
	}
	printf("terrain: %zu vertices, best of 300: %.0f us\n", vertices, best);
}

int main(int argc, char **argv)
{
	set_default_settings();
	g_settings = Settings::createLayer(SL_GLOBAL);
	setLight(LIGHT_CURVES[0]);

	SIrrlichtCreationParameters params;
	params.DriverType = video::EDT_NULL;
	IrrlichtDevice *device = createDeviceEx(params);
	if (!device) {
		fprintf(stderr, "no null device\n");
		return 1;
	}
	if (argc == 2 && !strcmp(argv[1], "bench")) {
		bench(device->getSceneManager());
		fflush(stdout);
		_Exit(0);
	}
	if (argc != 5)
		return 1;
	int scenes = atoi(argv[2]);
	g_rng = atoll(argv[3]);

	Writer w;
	w.data = "MESHREF1";
	DummyGameDef server;
	auto *mgr = server.getWritableNodeDefManager();
	for (int kind = 0; kind < 8; kind++) {
		for (int type = 0; type < NodeDrawType_END; type++) {
			if (kind > 0 && (type == NDT_AIRLIKE || type == NDT_LIQUID || type == NDT_FLOWINGLIQUID))
				continue;
			std::string name = "t:" + std::to_string(type) + "_" + std::to_string(kind);
			mgr->set(name, randomNode(name, (NodeDrawType)type));
			if (type == NDT_NODEBOX || type == NDT_MESH || type == NDT_PLANTLIKE) {
				name += "b";
				mgr->set(name, randomNode(name, (NodeDrawType)type));
			}
		}
	}
	addLiquid(mgr, "water", false);
	addLiquid(mgr, "lava", true);
	mgr->resolveCrossrefs();
	std::ostringstream os(std::ios::binary);
	mgr->serialize(os, LATEST_PROTOCOL_VERSION);
	w.str(os.str());

	std::map<std::string, scene::SMesh *> meshes;
	w.put<u32>(2);
	for (int i = 0; i < 2; i++) { // the third one is missing
		std::string name = "mesh" + std::to_string(i);
		auto *m = meshes[name] = randomMesh(i == 0);
		w.str(name);
		w.put<u32>(m->getMeshBufferCount());
		for (u32 j = 0; j < m->getMeshBufferCount(); j++) {
			auto *b = m->getMeshBuffer(j);
			w.put<u32>(m->getTextureSlot(j));
			putGeometry(w, (video::S3DVertex *)b->getVertices(), b->getVertexCount(),
					b->getIndices(), b->getIndexCount());
		}
	}

	const TextureSettings VARIANTS[] = {
		{LEAVES_FANCY, WORLDALIGN_ENABLE, AUTOSCALE_DISABLE, 192, true, false, true},
		{LEAVES_SIMPLE, WORLDALIGN_FORCE, AUTOSCALE_ENABLE, 64, true, true, true},
		{LEAVES_OPAQUE, WORLDALIGN_FORCE_NODEBOX, AUTOSCALE_FORCE, 128, false, true, true},
		{LEAVES_FANCY, WORLDALIGN_DISABLE, AUTOSCALE_DISABLE, 16, true, false, true},
	};
	w.put<u32>(std::size(VARIANTS));
	for (auto &set : VARIANTS) {
		FakeClient client;
		client.smgr = device->getSceneManager();
		client.meshes = meshes;
		loadVisuals(client, os.str(), set);
		w.put<u8>(set.leaves_style);
		w.put<u8>(set.world_aligned_mode);
		w.put<u8>(set.autoscale_mode);
		w.put<u16>(set.node_texture_size);
		w.put<u8>(set.translucent_liquids);
		w.put<u8>(set.connected_glass);
		u32 size = client.ndef()->size();
		w.put<u32>(size);
		for (u32 id = 0; id < size; id++) {
			auto &f = client.ndef()->get((content_t)id);
			w.put<u8>(f.drawtype);
			w.put<u8>(f.alpha);
			w.put<u8>(f.visuals->solidness);
			w.put<u8>(f.visuals->visual_solidness);
			w.put<u32>(f.visuals->minimap_color.color);
		}
		auto &curve = LIGHT_CURVES[&set - VARIANTS];
		setLight(curve);
		for (float v : curve)
			w.put<f32>(v);
		w.put<u32>(scenes);
		for (int i = 0; i < scenes; i++)
			putScene(w, client, 1 + rnd(5), 20 + rnd(80));

		auto *wield = new WieldMeshSceneNode(client.smgr);
		g_max_vertices = atoi(argv[4]);
		items(w, client, wield);
		g_max_vertices = 0xfffffffe;
	}
	std::ofstream(argv[1], std::ios::binary) << w.data;
	printf("%zu bytes\n", w.data.size());
	fflush(stdout);
	_Exit(0);
}
