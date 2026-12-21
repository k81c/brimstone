function f(a) { let x = a + 1; x += 2; x += 3; x += 4; x += 5; x += 6; x += 7; x += 8; x += 9; return x; }
function loop(n) { let s = 0; for (let i = 0; i < n; i++) s += f(i) & 7; return s; }
loop(100000);
let best = 1e9;
for (let k = 0; k < 5; k++) { const t = Date.now(); loop(1000000); best = Math.min(best, Date.now() - t); }
console.log(best);
