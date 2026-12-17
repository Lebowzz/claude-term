// Dev tool: renders the pixel critter into assets/icon.png and assets/icon.ico (PNG-compressed, 16-256 px).
// Run:  node tools/make_icon.js
const fs = require("fs"), zlib = require("zlib");
// Palette = the idle critter green from src/mascot.rs (state_color Idle; hi/lo = mix 28% white / 38% black, as in mascot::draw).
const body = [120, 190, 140], hi = [158, 208, 172], lo = [74, 118, 87], ink = [24, 24, 30], bg = [28, 29, 36];
// 15x14 pixel grid, same silhouette as src/mascot.rs (awake).
const G = Array.from({ length: 14 }, () => Array(15).fill(null));
const R = (x, y, w, h, c) => { for (let j = 0; j < h; j++) for (let i = 0; i < w; i++) G[y + j][x + i] = c; };
R(4, 4, 7, 1, hi); R(3, 5, 9, 4, body); R(4, 9, 7, 1, lo);       // body
R(1, 6, 2, 2, body); R(12, 6, 2, 2, body);                        // arms
for (const x of [4, 6, 8, 10]) R(x, 10, 1, 2, lo);                // legs
R(5, 6, 1, 2, ink); R(9, 6, 1, 2, ink);                           // eyes
function pixel(px, py, S) {                                       // colour at (px,py) of an SxS image
  const u = S / 256, x = px / u, y = py / u;
  // rounded dark tile
  const r = 52, cx = Math.min(Math.max(x, r), 256 - r), cy = Math.min(Math.max(y, r), 256 - r);
  if ((x - cx) ** 2 + (y - cy) ** 2 > r * r) return [0, 0, 0, 0];
  const gx = Math.floor((x - 23) / 14), gy = Math.floor((y - 32) / 14);
  const c = gx >= 0 && gx < 15 && gy >= 0 && gy < 14 ? G[gy][gx] : null;
  return c ? [...c, 255] : [...bg, 255];
}
function render(S) {
  const buf = Buffer.alloc(S * S * 4), N = 3;
  for (let py = 0; py < S; py++) for (let px = 0; px < S; px++) {
    let a = [0, 0, 0, 0];
    for (let sy = 0; sy < N; sy++) for (let sx = 0; sx < N; sx++) {
      const c = pixel(px + (sx + .5) / N, py + (sy + .5) / N, S);
      a[0] += c[0] * c[3]; a[1] += c[1] * c[3]; a[2] += c[2] * c[3]; a[3] += c[3];
    }
    const o = (py * S + px) * 4;
    if (a[3] > 0) { buf[o] = a[0] / a[3]; buf[o + 1] = a[1] / a[3]; buf[o + 2] = a[2] / a[3]; buf[o + 3] = a[3] / (N * N); }
  }
  return buf;
}
function png(S, rgba) {
  const crcT = (b) => { let c = ~0; for (const x of b) { c ^= x; for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xEDB88320 & -(c & 1)); } return ~c >>> 0; };
  const chunk = (t, d) => { const l = Buffer.alloc(4); l.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const c = Buffer.alloc(4); c.writeUInt32BE(crcT(td)); return Buffer.concat([l, td, c]); };
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(S, 0); ihdr.writeUInt32BE(S, 4); ihdr[8] = 8; ihdr[9] = 6;
  const raw = Buffer.alloc((S * 4 + 1) * S);
  for (let y = 0; y < S; y++) { raw[y * (S * 4 + 1)] = 0; rgba.copy(raw, y * (S * 4 + 1) + 1, y * S * 4, (y + 1) * S * 4); }
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", zlib.deflateSync(raw, { level: 9 })), chunk("IEND", Buffer.alloc(0))]);
}
const sizes = [16, 32, 48, 64, 128, 256], pngs = sizes.map((s) => png(s, render(s)));
fs.writeFileSync("assets/icon.png", pngs[pngs.length - 1]);
const head = Buffer.alloc(6); head.writeUInt16LE(1, 2); head.writeUInt16LE(sizes.length, 4);
let off = 6 + 16 * sizes.length; const ents = [];
sizes.forEach((s, i) => { const e = Buffer.alloc(16); e[0] = s === 256 ? 0 : s; e[1] = s === 256 ? 0 : s; e.writeUInt16LE(1, 4); e.writeUInt16LE(32, 6); e.writeUInt32LE(pngs[i].length, 8); e.writeUInt32LE(off, 12); off += pngs[i].length; ents.push(e); });
fs.writeFileSync("assets/icon.ico", Buffer.concat([head, ...ents, ...pngs]));
console.log("wrote assets/icon.png + icon.ico", fs.statSync("assets/icon.ico").size, "bytes");
