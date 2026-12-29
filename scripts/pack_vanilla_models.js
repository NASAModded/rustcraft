// Packs the vanilla entity model geometry (dumped from the Minecraft 1.21.1 client model
// definitions via Fabric's runtime model loader) into a compact binary read by
// `src/render/vmodel.rs` at runtime.
//
// Usage: node scripts/pack_vanilla_models.js <dump.json> <out.bin>
//
// Input JSON shape:
//   { "layers": { "<id>#<name>": { "tw": 64, "th": 32, "root": Part } } }
//   Part = { n, p: [x,y,z], r: [pitch,yaw,roll], c: [ [ 4 * [x,y,z,u,v] ]... ], ch: { name: Part } }
//   Positions are vanilla model pixels (Y down, +X is the entity's left, front is -Z); UVs are
//   in texture pixels with origin at the top-left.

const fs = require('fs');

const [inPath, outPath] = process.argv.slice(2);
if (!inPath || !outPath) {
  console.error('usage: node pack_vanilla_models.js <dump.json> <out.bin>');
  process.exit(2);
}
const dump = JSON.parse(fs.readFileSync(inPath, 'utf8'));
const layers = dump.layers;

const chunks = [];
function u8(v) { chunks.push(Buffer.from([v & 255])); }
function u16(v) { const b = Buffer.alloc(2); b.writeUInt16LE(v, 0); chunks.push(b); }
function f32(v) { const b = Buffer.alloc(4); b.writeFloatLE(v, 0); chunks.push(b); }
function str(s) { const b = Buffer.from(s, 'utf8'); u16(b.length); chunks.push(b); }

let quadCount = 0;
function writePart(p) {
  str(p.n);
  for (const v of p.p) f32(v);
  for (const v of p.r) f32(v);
  // Flatten cuboid quads; skip degenerate quads (zero area) which add nothing visually.
  const quads = [];
  for (const cub of p.c || []) {
    for (const q of cub) {
      if (!q || q.length < 4) continue;
      quads.push(q);
    }
  }
  u16(quads.length);
  for (const q of quads) {
    for (let i = 0; i < 4; i++) {
      const v = q[i];
      f32(v[0]); f32(v[1]); f32(v[2]); f32(v[3]); f32(v[4]);
    }
    quadCount++;
  }
  const keys = Object.keys(p.ch || {}).sort();
  u16(keys.length);
  for (const k of keys) writePart(p.ch[k]);
}

const buf4 = Buffer.from('FVM2');
chunks.push(buf4);
u16(Object.keys(layers).length);
for (const name of Object.keys(layers).sort()) {
  const l = layers[name];
  str(name);
  u16(l.tw);
  u16(l.th);
  let root = l.root;
  if (!root.n) root = { ...root, n: 'root' };
  writePart(root);
}
const out = Buffer.concat(chunks);
fs.writeFileSync(outPath, out);
console.log('packed', Object.keys(layers).length, 'layers,', quadCount, 'quads ->', outPath, out.length, 'bytes');
