// Runs Luanti's own sky and clouds and writes inputs and results for tests/reference.rs.
// See build.sh.
#include <algorithm>
#include <array>
#include <cmath>
#include <fstream>
#include <iostream>
#include <memory>
#include <mutex>
#include <optional>
#include <set>
#include <sstream>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <variant>
#include <unistd.h>
#define private public
#define protected public
#include "client/renderingengine.h"
#include "client/shader.h"
#include "client/texturesource.h"
#include "client/sky.h"
#include "client/clouds.h"
#include "client/camera.h"
#include "defaultsettings.h"
#include "settings.h"
#include "player.h"
#include "profiler.h"
#include "noise.h"
#include "CNullDriver.h"
#include "CSceneManager.h"
#include "CIrrDeviceStub.h"
#include <irrlicht.h>
#undef private
#undef protected
#include "common.h"

// Files named "tone*" (tonemaps) and "my*" exist.
class Textures : public ITextureSource
{
public:
	std::map<std::string, FakeTexture *> all;
	std::map<const video::ITexture *, std::string> names;
	video::ITexture *getTexture(const std::string &name, u32 *id = nullptr) override
	{
		auto &t = all[name];
		if (!t) {
			t = new FakeTexture(name, name.find("tone") == 0 ? 512 : 16, name.find("tone") == 0 ? 1 : 16);
			PcgRandom r(name.size() * 77 + name[4]);
			for (auto &p : t->data)
				p = r.next();
			names[t] = name;
		}
		return t;
	}
	u32 getTextureId(const std::string &) override { return 0; }
	std::string getTextureName(u32) override { return ""; }
	video::ITexture *getTexture(u32) override { return nullptr; }
	video::ITexture *addArrayTexture(const std::vector<std::string> &, u32 *) override { return nullptr; }
	bool needFilterForMesh() const override { return false; }
	Palette *getPalette(const std::string &) override { return nullptr; }
	bool isKnownSourceImage(const std::string &n) override
	{ return n.find("tone") == 0 || n.find("my") == 0; }
	core::dimension2du getTextureDimensions(const std::string &) override { return {16, 16}; }
	video::SColor getTextureAverageColor(const std::string &) override { return {}; }
};

class Shaders : public IShaderSource
{
public:
	ShaderInfo info;
	const ShaderInfo &getShaderInfo(u32) override { return info; }
	u32 getShader(const std::string &, const ShaderConstants &, video::E_MATERIAL_TYPE,
			IShaderUniformSetterRC *) override { return 0; }
	bool supportsSampler2DArray() const override { return false; }
};

static Recorder *g_driver;
static scene::ISceneManager *g_smgr;

static void skies(const char *path, RenderingEngine *engine, Textures *tex, Shaders *shaders)
{
	Out o(path);
	Rand r(7);
	const int cases = 40, steps = 12;
	o.u(cases);
	// The tonemaps
	for (const char *n : {"tone1.png", "tone2.png"}) {
		auto *t = (FakeTexture *)tex->getTexture(n);
		for (u32 p : t->data)
			o.u(p);
	}
	auto *camera = g_smgr->addCameraSceneNode();
	for (int n = 0; n < cases; n++) {
		bool directional = r.b(85);
		g_settings->setBool("directional_colored_fog", directional);
		int seed = n + 5;
		mysrand(seed);
		Sky sky(0, engine, tex, shaders);
		sky.grab();
		o.u(seed); o.u(directional);
		u32 set = n < 6 ? 0 : r.i(0, 31);
		o.u(set);
		if (set & 1) {
			int type = r.i(0, 3);
			o.u(type);
			SkyColor c{r.c(), r.c(), r.c(), r.c(), r.c(), r.c(), r.c()};
			for (auto x : {c.day_sky, c.day_horizon, c.dawn_sky, c.dawn_horizon, c.night_sky, c.night_horizon, c.indoors})
				o.c(x);
			video::SColor bg = r.c(), sun = r.c(), moon = r.c();
			o.c(bg); o.c(sun); o.c(moon);
			bool custom = r.b(50);
			o.u(custom);
			f32 tilt = r.b(50) ? r.f(-60, 60) : SkyboxParams::INVALID_SKYBOX_TILT;
			o.u(tilt != SkyboxParams::INVALID_SKYBOX_TILT);
			o.x(tilt);
			// As in Game::handleClientEvent_SetSky
			sky.setVisible(false);
			sky.setCloudsEnabled(true);
			sky.clearSkyboxTextures();
			if (type <= 1) {
				sky.setVisible(true);
				sky.setSkyColors(c);
				sky.setHorizonTint(sun, moon, custom ? "custom" : "default");
			} else if (type == 2) {
				sky.setFallbackBgColor(bg);
				sky.setHorizonTint(sun, moon, custom ? "custom" : "default");
				for (int i = 0; i < 6; i++)
					sky.addTextureToSkybox("side.png", i, tex);
			} else {
				sky.setFallbackBgColor(bg);
				sky.setHorizonTint(bg, bg, "custom");
			}
			sky.setBodyOrbitTilt(tilt);
		}
		if (set & 2) {
			int t = r.i(0, 3), m = r.i(0, 2);
			bool visible = r.b(80), rise = r.b(80);
			f32 scale = r.f(0.1, 4);
			o.u(visible); o.u(t); o.u(m); o.u(rise); o.x(scale);
			const char *T[] = {"", "sun.png", "mysun.png", "missing.png"};
			const char *M[] = {"", "tone1.png", "missingtone.png"};
			sky.setSunVisible(visible);
			sky.setSunTexture(T[t], M[m], tex);
			sky.setSunScale(scale);
			sky.setSunriseVisible(rise);
			sky.setSunriseTexture("", tex);
		}
		if (set & 4) {
			int t = r.i(0, 3), m = r.i(0, 2);
			bool visible = r.b(80);
			f32 scale = r.f(0.1, 4);
			o.u(visible); o.u(t); o.u(m); o.x(scale);
			const char *T[] = {"", "moon.png", "mymoon.png", "missing.png"};
			const char *M[] = {"", "tone2.png", "missingtone.png"};
			sky.setMoonVisible(visible);
			sky.setMoonTexture(T[t], M[m], tex);
			sky.setMoonScale(scale);
		}
		if (set & 8) {
			bool visible = r.b(80);
			int count = r.i(0, 300);
			video::SColor c = r.c();
			f32 scale = r.f(0.1, 3), day = r.b(50) ? 0.0f : r.f(0, 1);
			u32 star_seed = r.b(50) ? r.i(1, 1000000) : 0;
			o.u(visible); o.u(count); o.c(c); o.x(scale); o.x(day); o.u(star_seed);
			sky.setStarsVisible(visible);
			sky.setStarCount(count);
			sky.setStarColor(c);
			sky.setStarScale(scale);
			sky.setStarDayOpacity(day);
			sky.setStarSeed(star_seed);
		}
		f32 time = r.f(0, 1);
		for (int k = 0; k < steps; k++) {
			time += r.b(20) ? r.f(0, 0.4) : 0.01f;
			time -= floorf(time);
			// Not the real curve, but near enough to hit every branch.
			f32 light = rangelim(1.2f - fabs(time - 0.5f) * 4.2f + 0.15f, 0.1f, 1.0f);
			f32 direct = r.f(0, 1);
			bool seen = r.b(80), front = r.b(20);
			f32 yaw = r.f(-20, 380), pitch = r.f(-90, 90);
			o.x(time); o.x(light); o.x(direct); o.u(seen); o.u(front); o.x(yaw); o.x(pitch);
			int repeat = r.b(20) ? 40 : 1;
			o.u(repeat);
			for (int q = 0; q < repeat; q++) {
				// Fog takes the tonemap's colour of the last picture; ours takes the current.
				g_driver->setTransform(video::ETS_WORLD, core::IdentityMatrix);
				g_smgr->setActiveCamera(camera);
				sky.m_time_of_day = time;
				sky.m_sunlight_seen = true;
				sky.render();
				sky.update(time, light, direct, seen, front ? CAMERA_MODE_THIRD_FRONT : CAMERA_MODE_FIRST, yaw, pitch);
				g_driver->draws.clear();
				g_driver->setTransform(video::ETS_WORLD, core::IdentityMatrix);
				g_smgr->setActiveCamera(camera);
				sky.render();
			}
			o.x(sky.getBrightness());
			o.c(sky.getBgColor()); o.c(sky.getSkyColor());
			auto cc = sky.getCloudColor();
			o.x(cc.r); o.x(cc.g); o.x(cc.b); o.x(cc.a);
			o.u(sky.getCloudsVisible());
			o.v3(sky.getSunDirection()); o.v3(sky.getMoonDirection());
			// Kind, colour of the material, vertices.
			o.u(g_driver->draws.size());
			for (auto &d : g_driver->draws) {
				int kind = 0;
				if (d.vertices.size() != 4 || d.indices.size() != 6) {
					o.u(9);
					o.c(d.material.ColorParam);
					o.m(d.world);
					// All stars once per case, relative to the world matrix
					o.u(k == 0 ? d.vertices.size() : 0);
					if (k == 0)
						for (auto &v : d.vertices)
							o.v3(v.Pos);
					continue;
				}
				if (d.material.getTexture(0)) {
					auto &name = tex->names[d.material.getTexture(0)];
					kind = name == "side.png" ? 1 : name == "sunrisebg.png" ? 2 : name == "mysun.png" ? 3
						: name == "mymoon.png" ? 4 : name == "missing.png" ? 5 : 99;
				}
				o.u(kind);
				for (int i = 0; i < 4; i++)
					o.vert(d.vertices[i]);
			}
		}
	}
	// Exponential smoothing is checked above; the camera distance only scales.
}

static void clouds(const char *path, Shaders *shaders)
{
	Out o(path);
	Rand r(9);
	const int cases = 24;
	o.u(cases);
	for (int n = 0; n < cases; n++) {
		bool is_3d = r.b(65), soft = r.b(50);
		int radius = r.i(8, 14);
		g_settings->setBool("enable_3d_clouds", is_3d);
		g_settings->setBool("soft_clouds", soft);
		g_settings->setU16("cloud_radius", radius);
		u32 seed = r.r.next();
		Clouds clouds(g_smgr, shaders, 0, seed);
		clouds.grab();
		o.u(is_3d); o.u(soft); o.u(radius); o.u(seed);
		bool custom = n > 3;
		o.u(custom);
		if (custom) {
			f32 density = r.f(0.0, 1.0), height = r.f(-200, 300), thickness = r.b(15) ? 0 : r.f(0, 40);
			auto bright = r.c(), ambient = r.c(), shadow = r.c();
			f32 sx = r.f(-20, 20), sy = r.f(-20, 20);
			o.x(density); o.c(bright); o.c(ambient); o.c(shadow); o.x(height); o.x(thickness); o.x(sx); o.x(sy);
			clouds.setDensity(density); clouds.setColorBright(bright); clouds.setColorAmbient(ambient);
			clouds.setColorShadow(shadow); clouds.setHeight(height); clouds.setThickness(thickness);
			clouds.setSpeed({sx, sy});
		}
		v3f camera = r.v(n % 2 ? 300000 : 3000);
		std::vector<video::S3DVertex> before;
		for (int k = 0; k < 6; k++) {
			f32 dt = r.b(50) ? 0.05f : r.f(0, 20);
			camera += r.v(k % 2 ? 1500 : 5);
			if (r.b(60))
				camera.Y = clouds.m_params.height * BS + r.f(-10, clouds.m_params.thickness * BS + 10);
			video::SColorf diffuse(r.f(0, 1.1), r.f(0, 1.1), r.f(0, 1.1), 1);
			v3s16 offset(floorf(camera.X / BS / 200) * 200, floorf(camera.Y / BS / 200) * 200, floorf(camera.Z / BS / 200) * 200);
			o.x(dt); o.v3(camera); o.x(diffuse.r); o.x(diffuse.g); o.x(diffuse.b);
			o.i(offset.X); o.i(offset.Y); o.i(offset.Z);
			clouds.updateCameraOffset(offset);
			clouds.step(dt);
			clouds.update(camera, diffuse);
			o.u(clouds.isCameraInsideCloud());
			o.c(clouds.getColor());
			g_driver->draws.clear();
			g_driver->setFog(0xff102030, video::EFT_FOG_LINEAR, 10, 20, 0, false, false);
			((scene::CSceneManager *)g_smgr)->CurrentRenderPass = scene::ESNRP_TRANSPARENT;
			clouds.render();
			o.u(g_driver->draws.size());
			for (auto &d : g_driver->draws) {
				o.v3(d.world.getTranslation());
				o.x(d.fog_start); o.x(d.fog_end);
				o.u(d.material.BackfaceCulling);
				bool same = before.size() == d.vertices.size() && std::equal(before.begin(), before.end(), d.vertices.begin());
				before = d.vertices;
				o.u(same);
				o.u(d.vertices.size());
				// A checksum of all, and some in full.
				u32 sum = 2166136261;
				for (auto &v : d.vertices) {
					u32 w[6];
					memcpy(w, &v.Pos, 12); memcpy(w + 3, &v.TCoords, 8); w[5] = v.Color.color;
					for (u32 x : {w[0], w[1], w[2], w[5]})
						sum = (sum ^ x) * 16777619;
				}
				o.u(sum);
				for (size_t i = 0; i < d.vertices.size(); i += 97)
					o.vert(d.vertices[i]);
			}
		}
	}
	// Raw noise
	for (int n = 0; n < 500; n++) {
		f32 x = r.f(-3000, 3000), y = r.f(-3000, 3000);
		u32 seed = r.r.next();
		o.x(x); o.x(y); o.u(seed);
		o.x(noise2d_fractal(x, y, seed, 3, 0.5));
	}
}

int main(int argc, char **argv)
{
	g_profiler = new Profiler();
	set_default_settings();
	g_settings = Settings::createLayer(SL_GLOBAL);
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
	Textures tex;
	Shaders shaders;
	std::string dir = argv[1];
	skies((dir + "/sky.bin").c_str(), engine, &tex, &shaders);
	clouds((dir + "/clouds.bin").c_str(), &shaders);
	fflush(nullptr);
	_exit(0);
}
