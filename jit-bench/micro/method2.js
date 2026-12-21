function methodCall(n) { const o = { v: 1, inc(d) { this.v += d; return this.v; } }; let s = 0; for (let i = 0; i < n; i++) s += o.inc(1) & 15; return s + o.v; }
methodCall(100000);
let best = 1e9;
for (let k = 0; k < 5; k++) { const t = Date.now(); methodCall(1000000); best = Math.min(best, Date.now() - t); }
console.log(best);
