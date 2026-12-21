function callLoop(n) { function add(a, b) { return a + b; } let s = 0; for (let i = 0; i < n; i++) s = add(s, i & 7); return s; }
callLoop(200000);
let best = 1e9;
for (let k = 0; k < 5; k++) { const t = Date.now(); callLoop(2000000); best = Math.min(best, Date.now() - t); }
console.log(best);
