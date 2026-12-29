// Runs Luanti's own particles, minimap and camera in a small made-up world and writes inputs
// and results for tests/world.rs. See build.sh.
#include <algorithm>
#include <array>
#include <cmath>
#include <condition_variable>
#include <deque>
#include <fstream>
#include <functional>
#include <iostream>
#include <list>
#include <memory>
#include <mutex>
#include <optional>
#include <queue>
#include <set>
#include <sstream>
#include <thread>
#include <unistd.h>
#include <unordered_map>
#include <unordered_set>
#include <variant>
#define private public
#define protected public
#include "client/client.h"
#include "client/clientenvironment.h"
#include "client/clientevent.h"
#include "client/clientmap.h"
#include "client/clientobject.h"
#include "client/content_cao.h"
#include "client/localplayer.h"
#include "client/node_visuals.h"
#include "client/renderingengine.h"
#include "client/shader.h"
#include "client/texturesource.h"
#include "client/wieldmesh.h"
#include "client/fontengine.h"
#include "script/scripting_client.h"
#include "collision.h"
#include "defaultsettings.h"
#include "dummygamedef.h"
#include "gettext.h"
#include "light.h"
#include "map.h"
#include "mapblock.h"
#include "mapsector.h"
#include "client/mtevent.h"
#include "noise.h"
#include <CMeshBuffer.h>
#include "porting.h"
#include "profiler.h"
#include "serverenvironment.h"
#include "server/serveractiveobject.h"
#include "settings.h"
#include "util/timetaker.h"
#include "voxel.h"
#include "CIrrDeviceStub.h"
#include "CNullDriver.h"
#include "CSceneManager.h"
#include <ICameraSceneNode.h>
#include <IGUIFont.h>
#include <SViewFrustum.h>
#include <irrlicht.h>
#include "common.h"

static Recorder *g_driver;
static scene::ISceneManager *g_smgr;
static std::map<const video::ITexture *, std::string> g_names;

// From here on the sources see classes that have only what they need.

class FakeTextures : public ITextureSource
{
public:
	std::map<std::string, video::ITexture *> all;
	video::ITexture *getTexture(const std::string &name, u32 *id = nullptr) override
	{
		if (name.empty())
			return nullptr;
		auto &t = all[name];
		if (!t) {
			if (name.find("minimap_mask") == 0) {
				auto *image = g_driver->createImageFromFile((std::string(getenv("TEXTURES")) + "/" + name).c_str());
				auto size = image->getDimension();
				auto *f = new FakeTexture(name, size.Width, size.Height);
				for (u32 y = 0; y < size.Height; y++)
				for (u32 x = 0; x < size.Width; x++)
					f->data[y * size.Width + x] = image->getPixel(x, y).color;
				t = f;
			} else {
				unsigned w = 16, h = 16;
				sscanf(name.c_str(), "%ux%u", &w, &h);
				auto *f = new FakeTexture(name, w, h);
				for (u32 i = 0; i < f->data.size(); i++)
					f->data[i] = i * 2654435761u;
				t = f;
			}
			g_names[t] = name;
		}
		return t;
	}
	u32 getTextureId(const std::string &) override { return 0; }
	std::string getTextureName(u32) override { return ""; }
	video::ITexture *getTexture(u32) override { return nullptr; }
	video::ITexture *addArrayTexture(const std::vector<std::string> &, u32 *) override { return nullptr; }
	bool needFilterForMesh() const override { return false; }
	Palette *getPalette(const std::string &) override { return nullptr; }
	bool isKnownSourceImage(const std::string &n) override { return true; }
	core::dimension2du getTextureDimensions(const std::string &) override { return {16, 16}; }
	video::SColor getTextureAverageColor(const std::string &) override { return {}; }
};

class FakeShaders : public IShaderSource
{
public:
	ShaderInfo info;
	const ShaderInfo &getShaderInfo(u32) override { return info; }
	u32 getShader(const std::string &, const ShaderConstants &, video::E_MATERIAL_TYPE,
			IShaderUniformSetterRC *) override { return 0; }
	bool supportsSampler2DArray() const override { return false; }
};

class FakeCAO : public ClientActiveObject
{
public:
	core::matrix4 matrix;
	v3f pos;
	f32 step_height = 6;
	ObjectProperties prop;
	ItemGroupList groups;
	FakeCAO() : ClientActiveObject(0, nullptr, nullptr) {}
	ActiveObjectType getType() const override { return ACTIVEOBJECT_TYPE_GENERIC; }
	bool getCollisionBox(aabb3f *) const override { return false; }
	bool getSelectionBox(aabb3f *) const override { return false; }
	bool collideWithObjects() const override { return false; }
	const v3f getPosition() const { return pos; }
	const core::matrix4 *getAbsolutePosRotMatrix() const { return &matrix; }
	f32 getStepHeight() const { return step_height; }
	const ObjectProperties &getProperties() const { return prop; }
	const ItemGroupList &getGroups() const { return groups; }
	bool isImmortal() const { return false; }
	void addToScene(ITextureSource *, scene::ISceneManager *) override {}
};

class FakePlayer
{
public:
	v3f position, speed, eye_offset, eye_offset_first, eye_offset_third, eye_offset_third_front;
	f32 yaw = 0, pitch = 0, zoom_fov = 0, hurt_tilt_timer = 0, hurt_tilt_strength = 0;
	f32 movement_gravity = 9.81f * BS;
	PlayerPhysicsOverride physics_override;
	PlayerControl control;
	PlayerFovSpec fov;
	FakeCAO *cao = nullptr, *parent = nullptr;
	bool touching_ground = false, swimming_vertical = false, in_liquid = false, is_climbing = false;
	video::SColor light_color{0xffffffff};
	v3f getPosition() const { return position; }
	v3f getSpeed() const { return speed; }
	v3f getEyeOffset() const { return eye_offset; }
	f32 getYaw() const { return yaw; }
	f32 getPitch() const { return pitch; }
	f32 getZoomFOV() const { return zoom_fov; }
	FakeCAO *getCAO() const { return cao; }
	FakeCAO *getParent() const { return parent; }
	aabb3f getCollisionbox() const { return aabb3f(-3, 0, -3, 3, 17, 3); }
	const PlayerControl &getPlayerControl() { return control; }
	const PlayerFovSpec &getFov() const { return fov; }
};

class FakeCamera
{
public:
	v3s16 offset;
	v3s16 getOffset() const { return offset; }
};

class FakeEvents
{
public:
	void put(SimpleTriggerEvent *e) { delete e; }
};

class FakeClient;
class FakeEnvironment : public Environment
{
public:
	FakeClient *client;
	Map *map = nullptr;
	FakePlayer player;
	std::map<u16, FakeCAO *> objects;
	v3s16 offset;
	FakeEnvironment(FakeClient *c);
	void step(f32) override {}
	Map &getMap() override { return *map; }
	Map &getClientMap() { return *map; }
	FakeClient *getGameDef() { return client; }
	FakePlayer *getLocalPlayer() { return &player; }
	FakeCAO *getGenericCAO(u16 id) { auto i = objects.find(id); return i == objects.end() ? nullptr : i->second; }
	v3s16 getCameraOffset() const { return offset; }
	void getActiveObjects(const v3f &, f32, std::vector<DistanceSortedActiveObject> &) {}
	void getSelectedActiveObjects(const core::line3d<f32> &, std::vector<PointedThing> &,
			const std::optional<Pointabilities> &) override {}
};

class FakeClient : public DummyGameDef
{
public:
	FakeTextures textures;
	FakeShaders shaders;
	FakeEnvironment env;
	FakeCamera camera;
	FakeEvents events;
	FakeClient() : env(this) {}
	bool isClient() override { return true; }
	ITextureSource *tsrc() { return &textures; }
	ITextureSource *getTextureSource() { return &textures; }
	IShaderSource *getShaderSource() { return &shaders; }
	scene::ISceneManager *getSceneManager() { return g_smgr; }
	FakeEnvironment &getEnv() { return env; }
	FakeCamera *getCamera() { return &camera; }
	FakeEvents *getEventManager() { return &events; }
	bool checkLocalPrivilege(const std::string &) { return true; }
	float getAnimationTime() { return 0; }
};
FakeEnvironment::FakeEnvironment(FakeClient *c) : Environment(c), client(c) {}

class FakeWield : public scene::ISceneNode
{
public:
	std::string item;
	aabb3f box{{0, 0, 0}};
	FakeWield(scene::ISceneManager *mgr, s32 id) : ISceneNode(mgr->getRootSceneNode(), mgr, id) {}
	void setItem(const ItemStack &i, FakeClient *) { item = i.name; }
	void setLightColorAndAnimation(video::SColor, float) {}
	void render() override {}
	const aabb3f &getBoundingBox() const override { return box; }
};

class FakeFont : public gui::IGUIFont
{
public:
	u32 size;
	core::rect<s32> last;
	void draw(const core::stringw &, const core::rect<s32> &r, video::SColor, bool = false,
			bool = false, const core::rect<s32> * = nullptr) override { last = r; }
	// Of no size, so that the text's corner is its centre.
	core::dimension2du getDimension(const wchar_t *) const override { return {0, 0}; }
	s32 getCharacterFromPos(const wchar_t *, s32) const override { return 0; }
	void setKerningWidth(s32) override {}
	void setKerningHeight(s32) override {}
	core::vector2di getKerning(const wchar_t, const wchar_t) const override { return {}; }
	void setInvisibleCharacters(const wchar_t *) override {}
};
struct FakeFonts
{
	FakeFont font;
	u32 user_size = 16;
	u32 getFontSize(FontMode) { return user_size; }
	FakeFont *getFont(u32 size) { font.size = size; return &font; }
};
static FakeFonts *fake_fonts = new FakeFonts;

#define Client FakeClient
#define ClientEnvironment FakeEnvironment
#define GenericCAO FakeCAO
#define LocalPlayer FakePlayer
#define WieldMeshSceneNode FakeWield
#define g_fontengine fake_fonts
#define Camera TestedCamera
#define Minimap TestedMinimap
#define axisAlignedCollision testedAxisAlignedCollision
#define g_collision_problems_encountered tested_problems
#define ClientParticleTexture TestedClientParticleTexture
#define ClientParticleTexRef TestedClientParticleTexRef
#define Particle TestedParticle
#define ParticleSpawner TestedParticleSpawner
#define ParticleBuffer TestedParticleBuffer
#define ParticleManager TestedParticleManager
#define MinimapUpdateThread TestedMinimapUpdateThread
#define MinimapMapblock TestedMinimapMapblock
#define collisionMoveSimple fakeMoveSimple
#define collision_check_intersection fake_check_intersection
#include "client/camera.h"
#include "client/minimap.h"
#include "collision.cpp"
#include "client/particles.h"
#include "client/particles.cpp"
#include "client/minimap.cpp"
#include "client/camera.cpp"

// ClientMap with nothing but the function that looks for light.
class TestedMap : public Map
{
public:
	v3f m_camera_position, m_camera_direction;
	const NodeDefManager *m_nodedef;
	TestedMap(FakeClient *client) : Map(client), m_nodedef(client->ndef()) {}
	int getBackgroundBrightness(float max_d, u32 daylight_factor, int oldvalue, bool *sunlight_seen_result);
};
#include "brightness.inc"

// ---- the world ----

static u32 mix(v3s16 p)
{
	u32 h = (u32)p.X * 73856093u ^ (u32)p.Y * 19349663u ^ (u32)p.Z * 83492791u;
	h *= 2654435761u;
	return h ^ h >> 15;
}

static MapNode nodeAt(v3s16 p)
{
	u32 h = mix(p);
	if (p.Y < -3 || h % 17 == 0)
		return MapNode(200 + (h >> 8) % 4, h >> 16, h >> 24);
	return MapNode(CONTENT_AIR, h >> 16);
}

static bool isLoaded(v3s16 b)
{
	return (b.X * 3 + b.Y * 5 + b.Z * 7 + 900) % 9 != 0;
}

static void makeWorld(FakeClient *client)
{
	auto *defs = client->getWritableNodeDefManager();
	const char *names[] = {"stone", "glass", "colored", "moving"};
	for (int i = 0; i < 4; i++) {
		ContentFeatures f;
		f.name = names[i];
		f.drawtype = i == 1 ? NDT_GLASSLIKE : NDT_NORMAL;
		f.alpha = i == 1 ? ALPHAMODE_BLEND : ALPHAMODE_OPAQUE;
		f.param_type = i == 1 ? CPT_LIGHT : CPT_NONE;
		f.color = video::SColor(255, 200, 100 + i, 50);
		f.walkable = true;
		for (int t = 0; t < 6; t++) {
			f.tiledef[t].name = i == 3 ? "16x64_moving.png" : std::string(names[i]) + std::to_string(t) + ".png";
			if (i == 2) {
				f.tiledef[t].has_color = true;
				f.tiledef[t].color = video::SColor(255, 40 * t, 10, 255 - t);
			}
		}
		// Ids must be the same on both sides.
		while (defs->m_next_id < 200 + i)
			defs->m_next_id++;
		content_t id = defs->set(f.name, std::move(f));
		if (id != 200 + i)
			abort();
	}
	for (auto &f : defs->m_content_features) {
		f.visuals.reset(new NodeVisuals());
		f.visuals->minimap_color = f.tiledef[0].name.empty() ? video::SColor(0) : video::SColor(255, 100, 150, 200);
		for (int t = 0; t < 6; t++) {
			auto &l = f.visuals->tiles[t].layers[0];
			l.has_color = f.tiledef[t].has_color;
			l.color = f.tiledef[t].color;
			l.scale = 1;
			if (f.name == "moving") {
				l.texture_id = 1;
				l.material_flags |= MATERIAL_FLAG_ANIMATION;
				l.frames = new std::vector<FrameSpec>(4);
				(*l.frames)[0].texture = client->textures.getTexture("16x64_moving.png^[verticalframe:4:0");
			}
		}
	}
	auto *map = new TestedMap(client);
	client->env.map = map;
	for (s16 z = -4; z < 4; z++)
	for (s16 x = -4; x < 4; x++) {
		auto *sector = new MapSector(map, {x, z}, client);
		map->m_sectors[{x, z}] = sector;
		for (s16 y = -4; y < 4; y++) {
			v3s16 b(x, y, z);
			if (!isLoaded(b))
				continue;
			auto *block = sector->createBlankBlock(y);
			for (s16 k = 0; k < 16; k++)
			for (s16 j = 0; j < 16; j++)
			for (s16 i = 0; i < 16; i++)
				block->setNodeNoCheck({i, j, k}, nodeAt(b * 16 + v3s16(i, j, k)));
		}
	}
}

// ---- particles ----

template <typename T> static T style(Rand &r, T t)
{
	t.style = (ParticleParamTypes::TweenStyle)r.i(0, 3);
	t.reps = r.i(1, 4);
	t.beginning = r.b(50) ? 0 : r.f(0, 0.9);
	return t;
}
static ParticleParamTypes::v3fRange vrange(Rand &r, f32 a)
{
	ParticleParamTypes::v3fRange v(r.v(a), r.v(a));
	v.bias = r.b(50) ? 0 : r.f(-3, 3);
	return v;
}
static ParticleParamTypes::f32Range frange(Rand &r, f32 a, f32 b)
{
	f32 x = r.f(a, b), y = r.f(a, b);
	ParticleParamTypes::f32Range v(std::min(x, y), std::max(x, y));
	v.bias = r.b(50) ? 0 : r.f(-3, 3);
	return v;
}
static ParticleParamTypes::v3fRangeTween vtween(Rand &r, f32 a)
{
	auto x = vrange(r, a), y = vrange(r, a);
	return style(r, ParticleParamTypes::v3fRangeTween(x, y));
}
static ParticleParamTypes::f32RangeTween ftween(Rand &r, f32 a, f32 b)
{
	auto x = frange(r, a, b), y = frange(r, a, b);
	return style(r, ParticleParamTypes::f32RangeTween(x, y));
}

static void put(Out &o, f32 v) { o.x(v); }
static void put(Out &o, v2f v) { o.v2(v); }
static void put(Out &o, v3f v) { o.v3(v); }
template <typename T, size_t N> static void put(Out &o, const ParticleParamTypes::Parameter<T, N> &p) { put(o, p.val); }
template <typename T> static void put(Out &o, const ParticleParamTypes::RangedParameter<T> &p)
{ put(o, p.min.val); put(o, p.max.val); o.x(p.bias); }
template <typename T> static void put(Out &o, const ParticleParamTypes::TweenedParameter<T> &p)
{ o.u((u32)p.style); o.u(p.reps); o.x(p.beginning); put(o, p.start); put(o, p.end); }

// Single particles with a negative length would hang.
static ServerParticleTexture texture(Rand &r, Out &o, bool may_be_negative)
{
	ServerParticleTexture t;
	const char *names[] = {"a.png", "b.png", "64x32_sheet.png", "16x128_strip.png"};
	int n = r.i(0, 3);
	t.string = names[n];
	t.blendmode = (ParticleParamTypes::BlendMode)r.i(0, 4);
	t.alpha = style(r, ParticleParamTypes::f32Tween(r.f(0, 1), r.f(0, 1)));
	f32 a = r.f(0, 2), b = r.f(0, 2), c = r.f(0, 2), d = r.f(0, 2);
	t.scale = style(r, ParticleParamTypes::v2fTween(v2f(a, b), v2f(c, d)));
	t.animation.type = TAT_NONE;
	o.u(n);
	if (n == 2) {
		t.animation.type = TAT_SHEET_2D;
		t.animation.sheet_2d.frames_w = 4;
		t.animation.sheet_2d.frames_h = 2;
		t.animation.sheet_2d.frame_length = may_be_negative && r.b(50) ? -r.f(0.5, 2) : r.f(0.02, 0.5);
		o.x(t.animation.sheet_2d.frame_length);
	} else if (n == 3) {
		t.animation.type = TAT_VERTICAL_FRAMES;
		t.animation.vertical_frames.aspect_w = 16;
		t.animation.vertical_frames.aspect_h = 16;
		t.animation.vertical_frames.length = may_be_negative && r.b(50) ? -r.f(0.5, 2) : r.f(0.1, 3);
		o.x(t.animation.vertical_frames.length);
	}
	t.animated = t.animation.type != TAT_NONE;
	o.u((u32)t.blendmode);
	put(o, t.alpha); put(o, t.scale);
	return t;
}

static void common(Rand &r, Out &o, CommonParticleParams &p, bool single)
{
	p.collisiondetection = r.b(40);
	p.collision_removal = r.b(20);
	p.vertical = r.b(30);
	p.glow = r.b(50) ? 0 : r.i(1, 14);
	int node = r.b(25) ? r.i(200, 203) : 0;
	o.u(p.collisiondetection); o.u(p.collision_removal); o.u(p.vertical); o.u(p.glow); o.u(node);
	if (node) {
		p.node = MapNode(node, 0, 7);
		p.node_tile = r.i(0, 6);
		o.u(p.node_tile);
	} else {
		p.texture = texture(r, o, !single);
		if (single)
			p.animation = p.texture.animation;
	}
}

static void particles(const char *path, FakeClient *client)
{
	Out o(path);
	Rand r(21);
	const int cases = 60;
	o.u(cases);
	auto &env = client->env;
	for (int n = 0; n < cases; n++) {
		int seed = 1000 + n;
		mysrand(seed);
		o.u(seed);
		ParticleManager manager(&env);
		env.player.position = r.v(300);
		env.player.yaw = r.f(0, 360);
		env.player.pitch = r.f(-90, 90);
		env.player.physics_override.gravity = r.f(0, 2);
		env.offset = v3s16(200 * r.i(-1, 1), 200 * r.i(-1, 1), 200 * r.i(-1, 1));
		if (r.b(50))
			env.offset = {0, 0, 0};
		u32 ratio = r.i(0, 1000);
		env.setDayNightRatioOverride(true, ratio);
		o.v3(env.player.position); o.x(env.player.yaw); o.x(env.player.pitch);
		o.x(env.player.physics_override.gravity * env.player.movement_gravity / BS);
		o.i(env.offset.X); o.i(env.offset.Y); o.i(env.offset.Z); o.u(ratio);

		// Two objects, with the matrix as the camera sees them.
		env.objects.clear();
		for (u16 id = 1; id <= 2; id++) {
			auto *cao = new FakeCAO();
			cao->pos = r.v(200);
			core::matrix4 m;
			v3f rot = r.v(180);
			m.setRotationDegrees(rot);
			o.v3(cao->pos);
			o.m(m);
			m.setTranslation(cao->pos - intToFloat(env.offset, BS));
			cao->matrix = m;
			env.objects[id] = cao;
		}

		// Single particles
		int singles = r.i(0, 10);
		o.u(singles);
		for (int i = 0; i < singles; i++) {
			auto *p = new ParticleParameters;
			common(r, o, *p, true);
			p->pos = r.v(30); p->vel = r.v(5); p->acc = r.v(10); p->drag = r.b(50) ? v3f() : r.v(2);
			p->expirationtime = r.f(0.05, 3); p->size = r.b(20) ? 0 : r.f(0.1, 10);
			p->jitter = r.b(50) ? ParticleParamTypes::v3fRange() : vrange(r, 5);
			p->bounce = r.b(50) ? ParticleParamTypes::f32Range() : frange(r, 0, 1);
			o.v3(p->pos); o.v3(p->vel); o.v3(p->acc); o.v3(p->drag);
			o.x(p->expirationtime); o.x(p->size);
			put(o, p->jitter); put(o, p->bounce);
			ClientEvent e;
			e.type = CE_SPAWN_PARTICLE;
			e.spawn_particle = p;
			manager.handleParticleEvent(&e, client, &env.player);
			e.type = CE_NONE;
		}
		// Crumbs
		int crumbs = r.i(0, 6);
		o.u(crumbs);
		for (int i = 0; i < crumbs; i++) {
			v3s16 p(r.i(-20, 20), r.i(-3, 20), r.i(-20, 20));
			MapNode node(r.i(200, 203), 0, r.i(0, 255));
			bool dug = r.b(30);
			o.i(p.X); o.i(p.Y); o.i(p.Z); o.u(node.param0); o.u(node.param2); o.u(dug);
			if (dug)
				manager.addDiggingParticles(&env.player, p, node);
			else
				manager.addNodeParticle(&env.player, p, node);
		}
		// One spawner, since several run in the order of a hash table
		bool spawner = r.b(80);
		o.u(spawner);
		if (spawner) {
			auto *p = new ParticleSpawnerParameters;
			common(r, o, *p, false);
			p->amount = r.i(0, 60);
			p->time = r.b(40) ? 0 : r.f(0.1, 4);
			p->pos = vtween(r, 20); p->vel = vtween(r, 4); p->acc = vtween(r, 5);
			p->drag = r.b(60) ? ParticleParamTypes::v3fRangeTween() : vtween(r, 1);
			p->radius = r.b(60) ? ParticleParamTypes::v3fRangeTween() : vtween(r, 5);
			p->jitter = r.b(60) ? ParticleParamTypes::v3fRangeTween() : vtween(r, 5);
			p->bounce = r.b(60) ? ParticleParamTypes::f32RangeTween() : ftween(r, 0, 1);
			p->exptime = ftween(r, 0.2, 3);
			p->size = r.b(10) ? ftween(r, 0, 0) : ftween(r, 0.1, 5);
			p->attractor_kind = (ParticleParamTypes::AttractorKind)r.i(0, 3);
			p->attract = ftween(r, -2, 2);
			p->attractor_origin = style(r, ParticleParamTypes::v3fTween(r.v(20), r.v(20)));
			p->attractor_direction = style(r, ParticleParamTypes::v3fTween(r.v(1), r.v(1)));
			p->attractor_attachment = r.b(60) ? 0 : r.i(1, 3);
			p->attractor_direction_attachment = r.b(60) ? 0 : r.i(1, 3);
			p->attractor_kill = r.b(50);
			// With an offset, the reference rounds differently, and a bounce can go the other way.
			u16 attached = env.offset != v3s16() || r.b(30) ? 0 : r.i(1, 3);
			o.u(p->amount); o.x(p->time);
			put(o, p->pos); put(o, p->vel); put(o, p->acc); put(o, p->drag); put(o, p->radius);
			put(o, p->jitter); put(o, p->bounce); put(o, p->exptime); put(o, p->size);
			o.u((u32)p->attractor_kind); put(o, p->attract);
			put(o, p->attractor_origin); put(o, p->attractor_direction);
			o.u(p->attractor_attachment); o.u(p->attractor_direction_attachment);
			o.u(p->attractor_kill); o.u(attached);
			int pool = r.b(60) ? 0 : r.i(1, 4);
			o.u(pool);
			for (int i = 0; i < pool; i++)
				p->texpool.push_back(texture(r, o, true));
			ClientEvent e;
			e.type = CE_ADD_PARTICLESPAWNER;
			e.add_particlespawner.p = p;
			e.add_particlespawner.attached_id = attached;
			e.add_particlespawner.id = 5;
			manager.handleParticleEvent(&e, client, &env.player);
			e.type = CE_NONE;
		}

		const int steps = 40;
		for (int k = 0; k < steps; k++) {
			f32 dt = r.b(80) ? 0.02f : r.f(0, 0.4);
			o.x(dt);
			manager.step(dt);
			// Only what was stepped at least once is drawn.
			std::vector<Particle *> live;
			for (auto &p : manager.m_particles)
				if (p->m_time > 0 || dt == 0)
					live.push_back(p.get());
			o.u(live.size());
			bool full = k % 8 == 7 || getenv("FULL");
			o.u(full);
			if (!full)
				continue;
			for (auto *p : live) {
				o.s(g_names[p->m_texture.ref]);
				o.u((u32)p->getBlendMode());
				auto *v = p->m_buffer->getVertices(p->m_index);
				for (int i = 0; i < 4; i++)
					o.vert(v[i]);
			}
		}
	}
}

// ---- minimap ----

static u32 sumOf(video::ITexture *t, bool heights)
{
	auto *f = (FakeTexture *)t;
	u32 sum = 2166136261;
	for (u32 p : f->data)
		sum = (sum ^ (heights ? p & 255 : p)) * 16777619;
	return sum;
}

static void minimaps(const char *path, FakeClient *client)
{
	Out o(path);
	Rand r(33);
	g_settings->setBool("minimap_double_scan_height", true);
	auto &env = client->env;
	const int cases = 40;
	o.u(cases);
	Minimap map(client);
	auto &thread = *map.m_minimap_update_thread;
	thread.stop();
	thread.wait();
	map.addMode(MINIMAP_TYPE_TEXTURE, 100, "", "90x60_map.png", 3);
	map.addMode(MINIMAP_TYPE_TEXTURE, 300, "", "90x60_map.png", 1);
	for (s16 z = -4; z < 4; z++)
	for (s16 y = -4; y < 4; y++)
	for (s16 x = -4; x < 4; x++) {
		v3s16 b(x, y, z);
		auto *block = env.map->getBlockNoCreateNoEx(b);
		if (!block)
			continue;
		VoxelManipulator vm;
		vm.addArea(VoxelArea(b * 16, b * 16 + v3s16(15, 15, 15)));
		block->copyTo(vm);
		auto *data = new MinimapMapblock;
		data->getMinimapNodes(&vm, client->ndef(), b * 16);
		map.addBlock(b, data);
	}
	std::vector<scene::ISceneNode *> nodes;
	for (int i = 0; i < 12; i++) {
		nodes.push_back(g_smgr->addEmptySceneNode());
		map.addMarker(nodes.back());
	}
	for (int n = 0; n < cases; n++) {
		int mode = r.i(1, 8);
		bool round = r.b(50);
		f32 yaw = r.f(0, 360);
		v3f pos = r.v(500);
		o.u(mode); o.u(round); o.x(yaw); o.v3(pos);
		map.setMinimapShape(round ? MINIMAP_SHAPE_ROUND : MINIMAP_SHAPE_SQUARE);
		map.setModeIndex(mode);
		map.setAngle(yaw);
		map.setPos(floatToInt(pos, BS));
		thread.doUpdate();
		auto *t = map.getMinimapTexture();
		o.u(sumOf(t, false));
		o.u(map.data->mode.type == MINIMAP_TYPE_SURFACE ? sumOf(map.data->heightmap_texture, true) : 0);
		o.v3(map.getYawVec());
		env.offset = client->camera.offset = v3s16(0, 200 * r.i(-1, 1), 0);
		for (auto *m : nodes) {
			v3f p = r.v(900);
			p.Y = pos.Y + r.f(-200, 200);
			o.v3(p);
			m->setPosition(p - intToFloat(client->camera.offset, BS));
			m->updateAbsolutePosition();
		}
		// The rectangle is so large that rounding does not matter.
		map.data->textures_initialised = false;
		g_driver->images.clear();
		map.drawMinimap(core::rect<s32>(0, 0, 100000, 100000));
		o.u(g_driver->images.size());
		for (auto &rect : g_driver->images) {
			o.x((rect.UpperLeftCorner.X + rect.LowerRightCorner.X) / 200000.0f);
			o.x((rect.UpperLeftCorner.Y + rect.LowerRightCorner.Y) / 200000.0f);
			o.x(rect.getWidth() / 100000.0f);
		}
	}
}

// ---- brightness ----

static void brightness(const char *path, FakeClient *client)
{
	Out o(path);
	Rand r(44);
	const int cases = 400;
	mysrand(77);
	o.u(cases);
	auto *map = (TestedMap *)client->env.map;
	for (int n = 0; n < cases; n++) {
		map->m_camera_position = r.v(500);
		if (r.b(70))
			map->m_camera_position.Y = r.f(-40, 200);
		map->m_camera_direction = r.v(1).normalize();
		u32 ratio = r.i(0, 1000);
		int old = r.i(0, 255);
		f32 max_d = r.f(50, 600);
		o.v3(map->m_camera_position); o.v3(map->m_camera_direction);
		o.u(ratio); o.u(old); o.x(max_d);
		bool sunlight = false;
		o.i(map->getBackgroundBrightness(max_d, ratio, old, &sunlight));
		o.u(sunlight);
	}
}

// ---- camera ----

static void cameras(const char *path, FakeClient *client, RenderingEngine *engine)
{
	Out o(path);
	Rand r(55);
	auto &env = client->env;
	auto &player = env.player;
	const int cases = 30, frames = 60;
	o.u(cases); o.u(frames);
	for (int n = 0; n < cases; n++) {
		// More than 180 degrees after widening for narrow windows turns the picture around.
		f32 fov = r.b(50) ? 72 : r.f(45, 110), bob = r.b(70) ? 1 : r.f(0, 5), range = r.f(20, 400);
		bool inertia = r.b(80);
		g_settings->setFloat("fov", fov);
		g_settings->setFloat("view_bobbing_amount", bob);
		g_settings->setFloat("viewing_range", range);
		g_settings->setBool("arm_inertia", inertia);
		o.x(fov); o.x(bob); o.x(range); o.u(inertia);
		MapDrawControl control;
		control.range_all = r.b(20);
		o.u(control.range_all);
		player = FakePlayer();
		FakeCAO cao, parent;
		if (r.b(80))
			player.cao = &cao;
		o.u(player.cao != nullptr);
		auto *camera = new Camera(control, client, engine);
		int mode = r.b(50) ? 0 : r.i(1, 2);
		o.u(mode);
		camera->setCameraMode((CameraMode)(CAMERA_MODE_FIRST + mode));
		player.eye_offset_first = r.b(60) ? v3f() : r.v(10);
		player.eye_offset_third = r.b(60) ? v3f() : r.v(10);
		player.eye_offset_third_front = r.b(60) ? v3f() : r.v(10);
		o.v3(player.eye_offset_first); o.v3(player.eye_offset_third); o.v3(player.eye_offset_third_front);
		u32 width = r.i(300, 2000), height = r.i(300, 2000);
		o.u(width); o.u(height);
		g_driver->OnResize({width, height});
		g_driver->ScreenSize = {width, height};
		player.position = r.v(300);
		if (n % 5 == 4)
			player.position = r.v(300000);
		player.position.Y = fabs(player.position.Y);
		player.yaw = r.f(0, 360);
		bool attached = r.b(15);
		o.u(attached);
		v3f speed = r.v(60);
		speed.Y = 0;
		for (int k = 0; k < frames; k++) {
			f32 dt = r.b(80) ? 0.0166f : r.f(0.001, 0.1);
			player.position += speed * dt;
			if (r.b(15))
				player.position.Y += r.f(-3, 8);
			player.yaw += r.b(50) ? 0 : r.f(-20, 20);
			player.pitch = rangelim(player.pitch + (r.b(50) ? 0 : r.f(-15, 15)), -89.5, 89.5);
			player.touching_ground = r.b(70);
			player.speed = speed;
			player.eye_offset = v3f(0, r.b(90) ? 16.25 : 13, 0);
			player.hurt_tilt_timer = r.b(70) ? 0 : r.f(0, 1.5);
			player.hurt_tilt_strength = r.b(70) ? 0 : r.f(1, 4);
			player.control.zoom = r.b(20);
			player.zoom_fov = r.b(50) ? 0 : r.f(5, 40);
			parent.pos = player.position + v3f(3, 4, 5);
			player.parent = attached ? &parent : nullptr;
			o.x(dt); o.v3(player.position); o.x(player.yaw); o.x(player.pitch); o.u(player.touching_ground);
			o.x(player.eye_offset.Y);
			// Tilt as the camera uses it
			o.x(player.hurt_tilt_timer); o.x(player.hurt_tilt_strength);
			o.u(player.control.zoom); o.x(player.zoom_fov);
			bool send_fov = r.b(5);
			o.u(send_fov);
			if (send_fov) {
				player.fov.is_multiplier = r.b(50);
				player.fov.fov = r.b(30) ? 0 : player.fov.is_multiplier ? r.f(0.3, 1.1) : r.f(20, 120);
				player.fov.transition_time = r.b(50) ? 0 : r.f(0.05, 0.5);
				// Would never end
				if (player.fov.fov == 0 && !camera->m_server_sent_fov)
					player.fov.transition_time = 0;
				o.x(player.fov.fov); o.u(player.fov.is_multiplier); o.x(player.fov.transition_time);
				camera->notifyFovChange();
			}
			if (r.b(5))
				camera->setDigging(r.i(0, 1));
			o.i(camera->m_digging_button); o.x(camera->m_digging_anim); o.x(camera->m_view_bobbing_anim);
			f32 reload = r.b(50) ? 1 : r.f(0, 1);
			o.x(reload);
			bool wield = r.b(10), animate = r.b(80);
			int item = r.i(0, 2);
			o.u(wield); o.u(animate); o.u(item);
			if (wield)
				camera->wield(ItemStack(item ? "item" + std::to_string(item) : "", 1, 0, client->idef()), animate);

			camera->updateOffset();
			camera->update(&player, dt, reload);

			o.i(camera->getOffset().X); o.i(camera->getOffset().Y); o.i(camera->getOffset().Z);
			o.v3(camera->getPosition()); o.v3(camera->getDirection());
			o.x(camera->getFovX()); o.x(camera->getFovY());
			auto *cn = camera->getCameraNode();
			o.x(cn->getNearValue()); o.x(cn->getFarValue()); o.x(control.wanted_range);
			o.m(cn->getViewMatrix()); o.m(cn->getProjectionMatrix());
			auto culled = camera->getFrustumCuller();
			for (int i = 0; i < 6; i++) {
				v3f p = camera->getPosition() + r.v(100);
				f32 radius = r.f(0, 30);
				o.v3(p); o.x(radius); o.u(culled(p, radius));
			}
			o.v3(camera->m_wieldnode->getPosition());
			core::matrix4 m;
			m.setRotationDegrees(camera->m_wieldnode->getRotation());
			o.m(m);
			o.s(camera->m_wieldnode->item);

			// Nametags
			auto *node = g_smgr->addEmptySceneNode();
			v3f at = camera->getPosition() + camera->getDirection() * r.f(-20, 800) + r.v(40);
			node->setPosition(at - intToFloat(camera->getOffset(), BS));
			node->updateAbsolutePosition();
			Nametag tag{node, "x", r.c(), std::nullopt, std::nullopt, v3f(0, r.f(0, 3), 0)};
			if (r.b(30)) tag.bgcolor = r.c();
			if (r.b(30)) tag.textsize = r.i(1, 200);
			tag.scale_z = r.b(50);
			fake_fonts->user_size = r.i(8, 40);
			o.v3(at); o.c(tag.textcolor); o.u(tag.bgcolor.has_value()); o.c(tag.bgcolor.value_or(video::SColor(0)));
			o.u(tag.textsize.value_or(0)); o.u(tag.scale_z); o.x(tag.pos.Y); o.u(fake_fonts->user_size);
			auto *t = camera->addNametag(tag);
			fake_fonts->font.last = core::rect<s32>(-99999, 0, 0, 0);
			fake_fonts->font.size = 0;
			g_driver->rectangles.clear();
			camera->drawNametags();
			auto last = fake_fonts->font.last;
			bool shown = last.UpperLeftCorner.X != -99999;
			o.u(shown);
			if (shown) {
				o.u(fake_fonts->font.size);
				o.i(last.UpperLeftCorner.X); o.i(last.UpperLeftCorner.Y);
				o.c(g_driver->rectangles.empty() ? video::SColor(0) : g_driver->rectangles[0]);
			}
			camera->removeNametag(t);
			node->remove();

			camera->step(dt);
		}
	}
}

int main(int argc, char **argv)
{
	g_profiler = new Profiler();
	set_default_settings();
	g_settings = Settings::createLayer(SL_GLOBAL);
	set_light_curve(1.0f);
	SIrrlichtCreationParameters params;
	params.DriverType = video::EDT_NULL;
	auto *device = createDeviceEx(params);
	g_driver = new Recorder(device->getFileSystem());
	g_smgr = new scene::CSceneManager(g_driver, nullptr);
	auto *stub = (CIrrDeviceStub *)device;
	stub->VideoDriver = g_driver;
	stub->SceneManager = g_smgr;
	auto *engine = (RenderingEngine *)calloc(1, sizeof(RenderingEngine));
	engine->m_device = device;
	RenderingEngine::s_singleton = engine;
	auto *client = new FakeClient;
	makeWorld(client);
	std::string dir = argv[1];
	particles((dir + "/particles.bin").c_str(), client);
	minimaps((dir + "/minimap.bin").c_str(), client);
	brightness((dir + "/brightness.bin").c_str(), client);
	cameras((dir + "/camera.bin").c_str(), client, engine);
	fflush(nullptr);
	_exit(0);
}
