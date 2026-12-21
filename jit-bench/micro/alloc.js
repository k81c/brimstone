function objectAlloc(n) { let s = 0; for (let i = 0; i < n; i++) { const o = { x: i, y: i + 1 }; s += o.x + o.y; } return s; }
objectAlloc(100000);
let best = 1e9;
for (let r = 0; r < 5; r++) { const t = Date.now(); objectAlloc(500000); best = Math.min(best, Date.now() - t); }
console.log(best);
