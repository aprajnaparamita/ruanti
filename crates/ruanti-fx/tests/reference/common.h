// Shared by the harnesses: a driver that remembers what is drawn, and the output format,
// little endian 32-bit words.
#pragma once
#include <cstdio>
#include <cstring>
#include <functional>
#include <map>
#include <string>
#include <vector>

struct Out
{
	FILE *f;
	Out(const char *path) : f(fopen(path, "wb")) { if (!f) abort(); }
	~Out() { fclose(f); }
	void u(u32 v) { fwrite(&v, 4, 1, f); }
	void i(s32 v) { u((u32)v); }
	void x(f32 v) { u32 w; memcpy(&w, &v, 4); u(w); }
	void c(video::SColor c) { u(c.color); }
	void v3(v3f v) { x(v.X); x(v.Y); x(v.Z); }
	void v2(v2f v) { x(v.X); x(v.Y); }
	void m(const core::matrix4 &m) { for (int k = 0; k < 16; k++) x(m[k]); }
	void vert(const video::S3DVertex &v) { v3(v.Pos); v2(v.TCoords); c(v.Color); }
	void s(const std::string &s) {
		u(s.size());
		std::string t = s;
		t.resize((s.size() + 3) / 4 * 4);
		fwrite(t.data(), 1, t.size(), f);
	}
};

class FakeTexture : public video::ITexture
{
public:
	std::vector<u32> data;
	FakeTexture(const std::string &name, u32 w, u32 h) :
		ITexture(name.c_str(), video::ETT_2D), data(w * h)
	{
		OriginalSize = Size = {w, h};
		ColorFormat = OriginalColorFormat = video::ECF_A8R8G8B8;
		Pitch = w * 4;
	}
	void *lock(video::E_TEXTURE_LOCK_MODE, u32, u32, video::E_TEXTURE_LOCK_FLAGS) override
	{ return data.data(); }
	void unlock() override {}
	void regenerateMipMapLevels() override {}
};

struct Draw
{
	video::SMaterial material;
	core::matrix4 world;
	std::vector<video::S3DVertex> vertices;
	std::vector<u16> indices;
	video::SColor fog; f32 fog_start, fog_end;
};

class Recorder : public video::CNullDriver
{
public:
	std::vector<Draw> draws;
	std::vector<core::rect<s32>> images;
	std::vector<video::SColor> rectangles;
	video::SMaterial current;
	Recorder(io::IFileSystem *fs) : CNullDriver(fs, {1600, 1000}) {}
	core::matrix4 transforms[video::ETS_COUNT];
	void setTransform(video::E_TRANSFORMATION_STATE s, const core::matrix4 &m) override { transforms[s] = m; }
	const core::matrix4 &getTransform(video::E_TRANSFORMATION_STATE s) const override { return transforms[s]; }
	void setMaterial(const video::SMaterial &m) override { current = m; }
	void drawVertexPrimitiveList(const void *v, u32 n, const void *idx, u32 prims,
			video::E_VERTEX_TYPE, scene::E_PRIMITIVE_TYPE, video::E_INDEX_TYPE) override
	{
		auto *p = (const video::S3DVertex *)v;
		auto *ip = (const u16 *)idx;
		Draw d{current, getTransform(video::ETS_WORLD), {p, p + n}, {ip, ip + prims * 3}};
		video::E_FOG_TYPE t; f32 density; bool a, b;
		getFog(d.fog, t, d.fog_start, d.fog_end, density, a, b);
		draws.push_back(std::move(d));
	}
	void draw2DImage(const video::ITexture *, const core::rect<s32> &dest, const core::rect<s32> &,
			const core::rect<s32> *, const video::SColor *const, bool) override { images.push_back(dest); }
	void draw2DRectangle(video::SColor c, const core::rect<s32> &, const core::rect<s32> *) override
	{ rectangles.push_back(c); }
	video::ITexture *addTexture(const io::path &name, video::IImage *image) override
	{
		auto size = image->getDimension();
		auto *t = new FakeTexture(name.c_str(), size.Width, size.Height);
		for (u32 y = 0; y < size.Height; y++)
		for (u32 x = 0; x < size.Width; x++)
			t->data[y * size.Width + x] = image->getPixel(x, y).color;
		return t;
	}
	void removeTexture(video::ITexture *) override {}
};

struct Rand
{
	PcgRandom r;
	Rand(u64 seed) : r(seed) {}
	f32 f(f32 a, f32 b) { return a + (b - a) * (r.next() % 100001) / 100000.0f; }
	int i(int a, int b) { return r.range(a, b); }
	bool b(int percent) { return i(1, 100) <= percent; }
	video::SColor c() { return video::SColor(r.next()); }
	v3f v(f32 a) { f32 x = f(-a, a), y = f(-a, a), z = f(-a, a); return {x, y, z}; }
};
