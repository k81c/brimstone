function propRead(n) { const o = { x: 3, y: 4 }; let s = 0; for (let i = 0; i < n; i++) s += o.x + o.y; return s; }
function protoRead(n) { const p = { x: 5 }; const o = Object.create(p); let s = 0; for (let i = 0; i < n; i++) s += o.x; return s; }
function polyRead(n) { const a = { x: 1 }, b = { y: 2, x: 3 }, c = { z: 9, y: 8, x: 7 }; let s = 0; for (let i = 0; i < n; i++) { const o = i % 3 === 0 ? a : i % 3 === 1 ? b : c; s += o.x; } return s; }
for (const [name, f, n] of [["prop", propRead, 2000000], ["proto", protoRead, 2000000], ["poly", polyRead, 1000000]]) {
  f(100000);
  let best = 1e9, r = 0;
  for (let k = 0; k < 5; k++) { const t = Date.now(); r = f(n); best = Math.min(best, Date.now() - t); }
  console.log(name, best, r);
}
