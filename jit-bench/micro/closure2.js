function closureLoop(n) { let c = 0; const inc = () => { c += 1; return c; }; let s = 0; for (let i = 0; i < n; i++) s += inc() & 7; return s; }
closureLoop(100000);
let best = 1e9;
for (let r = 0; r < 5; r++) { const t = Date.now(); closureLoop(1000000); best = Math.min(best, Date.now() - t); }
console.log(best);
