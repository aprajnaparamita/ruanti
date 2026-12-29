// Loads models with Luanti's own code and prints what it computes, for comparison with
// ruanti-model. See README.md in this folder.
//
// usage: harness <max samples per buffer> < list      (list lines: label<TAB>path)

#include "AnimatedMeshSceneNode.h"
#include "BoneSceneNode.h"
#include "CFileSystem.h"
#include "CNullDriver.h"
#include "CSceneManager.h"
#include "IReadFile.h"
#include "SSkinMeshBuffer.h"
#include "SkinnedMesh.h"
#include "activeobject.h"
#include "os.h"

#include <cstdio>
#include <fstream>
#include <iostream>
#include <map>
#include <sstream>

namespace core {
const matrix4 IdentityMatrix;
}
namespace video {
const SMaterial IdentityMaterial;
IVideoDriver *createNullDriver(io::IFileSystem *io, const core::dimension2d<u32> &screenSize);
IImageLoader *createImageLoaderJPG() { return nullptr; }
IImageLoader *createImageLoaderTGA() { return nullptr; }
IImageLoader *createImageLoaderPNG() { return nullptr; }
IImageWriter *createImageWriterJPG() { return nullptr; }
IImageWriter *createImageWriterPNG() { return nullptr; }
}
namespace io {
IFileSystem *createFileSystem();
}

static size_t max_samples = 4;

static std::string escape(const std::string &s)
{
	std::string out = "\"";
	char buf[8];
	for (unsigned char c : s) {
		if (c <= ' ' || c == '"' || c == '%' || c >= 127) {
			snprintf(buf, sizeof buf, "%%%02x", c);
			out += buf;
		} else {
			out += c;
		}
	}
	return out + "\"";
}

static void print(const v3f &v) { printf(" %.9g %.9g %.9g", v.X, v.Y, v.Z); }
static void print(const aabb3f &b) { print(b.MinEdge); print(b.MaxEdge); }
static void print(const core::matrix4 &m)
{
	for (int i = 0; i < 16; i++)
		printf(" %.9g", m[i]);
}

template <typename F>
static void sample(u32 n, F f)
{
	if (n == 0)
		return;
	const u32 step = std::max<u32>(1, (n + max_samples - 1) / max_samples);
	for (u32 i = 0; i < n; i += step)
		f(i);
}

struct Player {
	scene::IAnimatedMesh *mesh;
	scene::SkinnedMesh *skinned;
	scene::AnimatedMeshSceneNode *node;
	BoneOverrideMap overrides;
	u32 time = 1;

	void step(u32 ms)
	{
		time += ms;
		node->OnAnimate(time);
	}

	void dump(const char *what)
	{
		printf("pose %s\nframes", what);
		std::map<u16, scene::TrackAnimSpec> tracks(
				node->getAnimation().tracks.begin(), node->getAnimation().tracks.end());
		for (auto &[nr, t] : tracks)
			printf(" %u %.9g", nr, t.cur_frame);
		printf("\nbox");
		print(node->getBoundingBox());
		printf("\n");
		if (!skinned)
			return;
		std::vector<core::matrix4> globals;
		for (u32 i = 0; i < skinned->getJointCount(); i++)
			globals.push_back(node->getJointNode(i)->getRelativeTransformation());
		skinned->calculateGlobalMatrices(globals);
		sample(globals.size(), [&](u32 i) {
			printf("joint %u", i);
			print(globals[i]);
			printf("\n");
		});
		skinned->rigidAnimation(globals);
		skinned->skinMesh(globals);
		for (u32 b = 0; b < skinned->getMeshBufferCount(); b++) {
			auto *buf = static_cast<scene::SSkinMeshBuffer *>(skinned->getMeshBuffer(b));
			sample(buf->getVertexCount(), [&](u32 i) {
				v3f pos = buf->getPosition(i), normal = buf->getNormal(i);
				buf->Transformation.transformVect(pos);
				printf("skinned %u %u", b, i);
				print(pos);
				print(buf->Transformation.rotateAndScaleVect(normal));
				printf("\n");
			});
		}
	}
};

static Player makePlayer(scene::ISceneManager *smgr, scene::IAnimatedMesh *mesh)
{
	Player p;
	p.mesh = mesh;
	p.skinned = dynamic_cast<scene::SkinnedMesh *>(mesh);
	if (p.skinned)
		p.skinned->resetAnimation();
	p.node = smgr->addAnimatedMeshSceneNode(mesh);
	return p;
}

static scene::TrackAnimSpec spec(f32 from, f32 to, f32 fps, bool loop, f32 blend, f32 model_max)
{
	scene::TrackAnimSpec s;
	s.setFrameRange(from, to);
	s.fps = fps;
	s.loop = loop;
	s.blend_duration = blend;
	s.cur_frame = fps >= 0 ? s.min_frame : s.max_frame;
	s.clamp(model_max);
	return s;
}

static void dumpModel(scene::ISceneManager *smgr, scene::IAnimatedMesh *mesh)
{
	auto *skinned = dynamic_cast<scene::SkinnedMesh *>(mesh);
	printf("box");
	print(mesh->getBoundingBox());
	printf("\n");
	for (u32 b = 0; b < mesh->getMeshBufferCount(); b++) {
		auto *buf = mesh->getMeshBuffer(b);
		printf("buffer %u %u %u %u", b, buf->getVertexCount(), buf->getIndexCount(),
				mesh->getTextureSlot(b));
		print(buf->getBoundingBox());
		printf("\n");
		sample(buf->getVertexCount(), [&](u32 i) {
			auto *v = static_cast<const video::S3DVertex *>(
					static_cast<const void *>((const char *)buf->getVertices() +
							i * buf->getVertexBuffer()->getElementSize()));
			printf("vertex %u %u", b, i);
			print(v->Pos);
			print(v->Normal);
			printf(" %.9g %.9g %u", v->TCoords.X, v->TCoords.Y, v->Color.color);
			if (skinned) {
				if (auto *w = static_cast<scene::SSkinMeshBuffer *>(buf)->getWeights()) {
					for (int k = 0; k < 4; k++)
						printf(" %u %.9g", w->getJointIds(i)[k], w->getWeights(i)[k]);
				}
			}
			printf("\n");
		});
		sample(buf->getIndexCount(), [&](u32 i) {
			printf("index %u %u %u\n", b, i, buf->getIndices()[i]);
		});
	}
	if (skinned) {
		printf("skinned_mesh %d %d\n", !skinned->isStatic(), skinned->hasWeights());
		for (u32 i = 0; i < skinned->getJointCount(); i++) {
			auto *j = skinned->getAllJoints()[i];
			printf("bone %u %d %s\n", i, j->ParentJointID ? (int)*j->ParentJointID : -1,
					j->Name ? escape(*j->Name).c_str() : "-");
		}
		for (u16 t = 0; t < skinned->getTrackCount(); t++) {
			auto &a = skinned->getAnimation(t);
			size_t keys = 0;
			for (auto &jk : a.joint_keys)
				keys += jk.keys.position.frames.size() + jk.keys.rotation.frames.size() +
						jk.keys.scale.frames.size();
			printf("track %u %.9g %zu %zu %s\n", t, a.end_frame, a.joint_keys.size(), keys,
					escape(a.name).c_str());
		}
		mesh->prepareForAnimation(0);
		skinned->updateStaticPose();
	}

	const u16 n_tracks = mesh->getTrackCount();
	{
		Player p = makePlayer(smgr, mesh);
		p.step(0);
		p.dump("rest");
	}
	for (u16 t = 0; t < std::min<u16>(n_tracks, 2); t++) {
		const f32 end = mesh->getMaxFrameNumber(t);
		// Plain playback over the whole track, paused at a few frames.
		for (f32 at : {0.0f, 0.13f, 0.5f, 0.77f, 1.0f}) {
			Player p = makePlayer(smgr, mesh);
			auto s = spec(0, end, 0, true, 0, end);
			s.cur_frame = at * end;
			p.node->getAnimation().tracks[t] = s;
			p.step(0);
			std::ostringstream name;
			name << "at " << t << " " << at;
			p.dump(name.str().c_str());
		}
		// Backwards, looping, then blending into a one-shot animation.
		Player p = makePlayer(smgr, mesh);
		p.node->getAnimation().tracks[t] = spec(end * 0.2f, end * 0.6f, end * -0.7f, true, 0, end);
		p.step(0);
		for (int i = 0; i < 4; i++)
			p.step(230);
		std::ostringstream name;
		name << "reverse " << t;
		p.dump(name.str().c_str());
		p.node->getAnimation().tracks[t] = spec(end * 0.7f, end * 9, end * 0.5f, false, 0.4f, end);
		for (int i = 0; i < 3; i++)
			p.step(90);
		name.str("");
		name << "blend " << t;
		p.dump(name.str().c_str());
		p.step(700);
		name.str("");
		name << "finished " << t;
		p.dump(name.str().c_str());
	}
	if (n_tracks > 1) {
		Player p = makePlayer(smgr, mesh);
		const f32 end0 = mesh->getMaxFrameNumber(0), end1 = mesh->getMaxFrameNumber(1);
		auto s0 = spec(0, end0, end0 * 0.3f, true, 0, end0);
		auto s1 = spec(0, end1, end1 * 0.3f, true, 0, end1);
		s0.priority = 1;
		p.node->getAnimation().tracks[0] = s0;
		p.node->getAnimation().tracks[1] = s1;
		p.step(0);
		p.step(1234);
		p.dump("two");
	}
	if (skinned && skinned->getJointCount() > 0 && !skinned->isStatic()) {
		Player p = makePlayer(smgr, mesh);
		// Same body as the callback in GenericCAO::addToScene().
		p.node->setOnAnimateCallback([&](f32 dtime) {
			for (auto it = p.overrides.begin(); it != p.overrides.end();) {
				BoneOverride &props = it->second;
				props.dtime_passed += dtime;
				if (props.isIdentity()) {
					it = p.overrides.erase(it);
					continue;
				}
				if (auto *bone = p.node->getJointNode(it->first.c_str())) {
					bone->setPosition(props.getPosition(bone->getPosition()));
					bone->setRotation(props.getRotationEulerDeg(bone->getRotation()));
					bone->setScale(props.getScale(bone->getScale()));
				}
				++it;
			}
		});
		const auto &joints = skinned->getAllJoints();
		int n = 0;
		for (auto *j : joints) {
			if (!j->Name || p.overrides.count(*j->Name))
				continue;
			BoneOverride o;
			o.position.vector = v3f(0.5f, -1.0f, 2.0f);
			o.position.absolute = n == 1;
			o.position.interp_duration = n == 2 ? 1.0f : 0.0f;
			o.rotation.next = core::quaternion(v3f(20, 50, -35) * core::DEGTORAD);
			o.rotation.absolute = n == 2;
			o.rotation.interp_duration = 0.8f;
			o.scale.vector = v3f(1.5f, 0.5f, 1.0f);
			o.scale.absolute = n == 0;
			o.scale.interp_duration = 0.3f;
			p.overrides[*j->Name] = o;
			if (++n == 3)
				break;
		}
		if (n_tracks > 0) {
			const f32 end = mesh->getMaxFrameNumber(0);
			p.node->getAnimation().tracks[0] = spec(0, end, end * 0.31f, true, 0, end);
		}
		p.step(0);
		p.step(400);
		p.dump("override");
		p.step(600);
		p.dump("overridden");
	}
}

int main(int argc, char **argv)
{
	if (argc > 1)
		max_samples = std::stoul(argv[1]);
	auto *fs = io::createFileSystem();
	auto *driver = video::createNullDriver(fs, {640, 480});
	std::string line;
	while (std::getline(std::cin, line)) {
		const auto tab = line.find('\t');
		const std::string label = line.substr(0, tab), path = line.substr(tab + 1);
		std::ifstream in(path, std::ios::binary);
		std::ostringstream ss;
		ss << in.rdbuf();
		const std::string data = ss.str();
		auto *file = fs->createMemoryReadFile(data.data(), data.size(), label.c_str());
		// A new one each time: the .x loader keeps data from the file before and trips over it.
		auto *smgr = new scene::CSceneManager(driver, nullptr);
		auto *mesh = smgr->getMesh(file);
		printf("model %s %s\n", escape(label).c_str(), mesh ? "ok" : "fail");
		if (mesh)
			dumpModel(smgr, mesh);
		fflush(stdout);
		smgr->drop();
		file->drop();
	}
	fflush(stdout);
	_Exit(0);
}
