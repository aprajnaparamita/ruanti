// Times bench.rs as WebAssembly; see there.
import { readFileSync } from "node:fs";

const names = [
	"5,000 particles",
	"5,000 particles, animated and fading",
	"5,000 particles, colliding, among scattered nodes",
	"5,000 particles, colliding, in open air",
	"cloud rebuild, 3D, radius 12",
	"cloud rebuild, flat, radius 62",
	"sky and fog, with the search for light",
	"minimap, surface, 256 nodes",
	"minimap, new map block",
];
const { instance } = await WebAssembly.instantiate(readFileSync(process.argv[2]), {});
names.forEach((name, what) => {
	instance.exports.run(what, 100);
	const start = performance.now();
	instance.exports.run(what, 500);
	console.log(`${name}: ${((performance.now() - start) * 2).toFixed(0)} µs`);
});
