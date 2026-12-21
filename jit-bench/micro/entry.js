function f(a) { let x = a; x = x * 3 + 1; x = x ^ (x >> 3); x = x * 5 - 2; x = x ^ (x << 1); x = x + (x >> 2); x = x * 7 + 3; x = x ^ (x >> 5); return x & 1023; }
function loop(n) { let s = 0; for (let i = 0; i < n; i++) s += f(i); return s; }
loop(100000);
let best = 1e9, r = 0;
for (let k = 0; k < 5; k++) { const t = Date.now(); r = loop(1000000); best = Math.min(best, Date.now() - t); }
console.log(best, r);
