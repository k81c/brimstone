function concatLoop(n) { let s = ""; for (let i = 0; i < n; i++) s = "x" + (i & 7); return s.length; }
concatLoop(1000);
let best = 1e9;
for (let k = 0; k < 5; k++) { const t = Date.now(); concatLoop(500000); best = Math.min(best, Date.now() - t); }
console.log(best);
