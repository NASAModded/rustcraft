// Packs the vanilla keyframe animation definitions (dumped from the Minecraft 1.21.1 client's
// `*Animations` classes) into the binary read by `src/render/vanim.rs`.
//
// Usage: node scripts/pack_vanilla_anims.js <dump.json> <out.bin>
//
// Input JSON: { "models": { "<AnimationsClass>": { "<FIELD>": { "len", "loop", "bones": {
//   "<bone>": [ { "t": "ROTATE"|"TRANSLATE"|"SCALE", "k": [ { "t", "v": [x,y,z], "c": bool } ] } ] } } } } }
// Output binary (little-endian): "FVA1", u16 modelCount; per model: str name, u16 animCount;
//   per anim: str field, f32 length, u8 looping, u16 boneCount; per bone: str name, u16 transCount;
//   per transform: u8 target (0 rotate, 1 translate, 2 scale), u16 keyCount;
//   per keyframe: f32 time, f32 x, f32 y, f32 z, u8 cubic.

const fs = require('fs');
const [inPath, outPath] = process.argv.slice(2);
if (!inPath || !outPath) {
  console.error('usage: node pack_vanilla_anims.js <dump.json> <out.bin>');
  process.exit(2);
}
const dump = JSON.parse(fs.readFileSync(inPath, 'utf8')).models;
const chunks = [];
const u8 = (v) => chunks.push(Buffer.from([v & 255]));
const u16 = (v) => { const b = Buffer.alloc(2); b.writeUInt16LE(v, 0); chunks.push(b); };
const i32 = (v) => { const b = Buffer.alloc(4); b.writeInt32LE(v, 0); chunks.push(b); };
const f32 = (v) => { const b = Buffer.alloc(4); b.writeFloatLE(v, 0); chunks.push(b); };
const str = (s) => { const b = Buffer.from(s, 'utf8'); u16(b.length); chunks.push(b); };

chunks.push(Buffer.from('FVA1'));
const models = Object.keys(dump).sort();
u16(models.length);
let totalAnims = 0, totalTrans = 0, totalKeys = 0;
for (const m of models) {
  str(m);
  const anims = Object.keys(dump[m]).sort();
  u16(anims.length);
  for (const a of anims) {
    const an = dump[m][a];
    str(a);
    f32(an.len);
    u8(an.loop ? 1 : 0);
    const bones = Object.keys(an.bones).sort();
    u16(bones.length);
    for (const bn of bones) {
      str(bn);
      const trans = an.bones[bn];
      u16(trans.length);
      for (const tr of trans) {
        u8(tr.t === 'ROTATE' ? 0 : tr.t === 'TRANSLATE' ? 1 : 2);
        u16(tr.k.length);
        for (const k of tr.k) {
          f32(k.t); f32(k.v[0]); f32(k.v[1]); f32(k.v[2]); u8(k.c ? 1 : 0);
          totalKeys++;
        }
        totalTrans++;
      }
    }
    totalAnims++;
  }
}
const out = Buffer.concat(chunks);
fs.writeFileSync(outPath, out);
console.log('packed', totalAnims, 'animations,', totalTrans, 'transforms,', totalKeys, 'keyframes ->', outPath, out.length, 'bytes');
