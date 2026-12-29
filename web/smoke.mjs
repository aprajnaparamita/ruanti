// Joins a game server through a running site, up to the point where the server knows us, and
// leaves again: node web/smoke.mjs https://example.org play
const [site, slug] = process.argv.slice(2);
if (!slug) throw new Error("usage: node smoke.mjs <site> <page>");
const origin = new URL(site).origin;

for (const path of ["/", `/${slug}`, "/ruanti/healthz", "/ruanti/servers.json"]) {
  const response = await fetch(origin + path);
  const body = await response.text();
  const title = /<title>(.*?)<\/title>/.exec(body)?.[1] ?? body.slice(0, 200).trim();
  console.log(path, response.status, new URL(response.url).pathname, JSON.stringify(title));
}

// What takes long to load has to come compressed, and only once.
const page = await (await fetch(`${origin}/${slug}`)).text();
const script = /<script[^>]* src="([^"]*)"/.exec(page)?.[1];
for (const file of [script, script?.replace(/[^/]*$/, "ruanti_bg.wasm")]) {
  const response = await fetch(new URL(file, `${origin}/ruanti/`));
  await response.arrayBuffer();
  const header = (name) => response.headers.get(name);
  const seen = ["content-type", "content-encoding", "cache-control"].map(header);
  console.log(file, response.status, ...seen);
  if (!response.ok) throw new Error("the page does not work without this file");
}

const PROTOCOL_ID = [0x4f, 0x45, 0x74, 0x03];
const packet = (peer, ...rest) => new Uint8Array([...PROTOCOL_ID, peer >> 8, peer & 255, 0, ...rest]);
const url = `${origin.replace(/^http/, "ws")}/ruanti/connect?server=${encodeURIComponent(slug)}`;
const started = Date.now();
const since = () => `${Date.now() - started} ms`;
// Not a browser, so it has to say itself which page it belongs to.
const ws = new WebSocket(url, { headers: { origin } });
ws.binaryType = "arraybuffer";
ws.onopen = () => {
  console.log("open after", since());
  // An empty reliable packet with sequence number 65500 is how Luanti says hello.
  ws.send(packet(0, 3, 0xff, 0xdc, 1));
};
ws.onmessage = ({ data }) => {
  const bytes = new Uint8Array(data);
  console.log("datagram after", since(), Buffer.from(bytes).toString("hex"));
  const isPeerId = bytes[7] === 3 && bytes[10] === 0 && bytes[11] === 1;
  if (!isPeerId) return;
  const peer = (bytes[12] << 8) | bytes[13];
  console.log("the server gave us peer id", peer);
  ws.send(packet(peer, 0, 0, bytes[8], bytes[9])); // acknowledge
  ws.send(packet(peer, 0, 3)); // disconnect
  setTimeout(() => ws.close(1000), 200);
  process.exitCode = 0;
};
ws.onclose = ({ code, reason }) => console.log("closed after", since(), code, reason);
ws.onerror = () => console.log("error after", since());
process.exitCode = 1;
