// Per-method callback fusion micros: 500-elem arrays, leaf callbacks,
// direct loops (same shape as bench.js arrayMap).
const a = []; for (let i = 0; i < 500; i++) a.push(i);
const d = []; for (let i = 0; i < 500; i++) d.push(i * 1.5);
function run(name, reps, f) { const t0 = Date.now(); const s = f(reps); console.log(name, Date.now() - t0, s); }
run("map", 2000, n => { let s = 0; for (let r = 0; r < n; r++) s += a.map(x => x * 2 + 1)[499]; return s; });
run("filter", 2000, n => { let s = 0; for (let r = 0; r < n; r++) s += a.filter(x => x % 3 === 0).length; return s; });
run("filterDouble", 2000, n => { let s = 0; for (let r = 0; r < n; r++) s += d.filter(x => x > 375).length; return s; });
run("forEach", 2000, n => { let s = 0; for (let r = 0; r < n; r++) { a.forEach(x => x * 2 + 1); s += 1; } return s; });
run("forEachScope", 2000, n => { let s = 0; for (let r = 0; r < n; r++) a.forEach(x => { s += x & 7; }); return s; });
run("reduce", 2000, n => { let s = 0; for (let r = 0; r < n; r++) s += a.reduce((acc, x) => acc + x, 0) % 100000; return s; });
run("reduceNoInit", 2000, n => { let s = 0; for (let r = 0; r < n; r++) s += a.reduce((acc, x) => acc + x) % 100000; return s; });
run("reduceRight", 2000, n => { let s = 0; for (let r = 0; r < n; r++) s += a.reduceRight((acc, x) => acc + x, 0) % 100000; return s; });
run("someLate", 2000, n => { let s = 0; for (let r = 0; r < n; r++) s += a.some(x => x === 499) ? 1 : 0; return s; });
run("everyAll", 2000, n => { let s = 0; for (let r = 0; r < n; r++) s += a.every(x => x >= 0) ? 1 : 0; return s; });
run("findLate", 2000, n => { let s = 0; for (let r = 0; r < n; r++) s += a.find(x => x === 499); return s; });
run("findIndexLate", 2000, n => { let s = 0; for (let r = 0; r < n; r++) s += a.findIndex(x => x === 499); return s; });
run("findMiss", 2000, n => { let s = 0; for (let r = 0; r < n; r++) s += a.find(x => x === 9999) === undefined ? 1 : 0; return s; });
