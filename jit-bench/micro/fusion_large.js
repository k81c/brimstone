// Large-array callback fusion: arrays big enough that one fusion
// call exhausts the 8192 segment budget (charge >= 4/iter, so
// ~2000 iters) and currently resumes in the Rust loop.
const a5k = []; for (let i = 0; i < 5000; i++) a5k.push(i);
const a100k = []; for (let i = 0; i < 100000; i++) a100k.push(i);
function run(name, reps, f) { const t0 = Date.now(); const s = f(reps); console.log(name, Date.now() - t0, s); }
run("map5k", 200, n => { let s = 0; for (let r = 0; r < n; r++) s += a5k.map(x => x * 2 + 1)[4999]; return s; });
run("filter5k", 200, n => { let s = 0; for (let r = 0; r < n; r++) s += a5k.filter(x => x % 3 === 0).length; return s; });
run("reduce5k", 200, n => { let s = 0; for (let r = 0; r < n; r++) s += a5k.reduce((acc, x) => acc + x, 0) % 100000; return s; });
run("forEach5k", 200, n => { let s = 0; for (let r = 0; r < n; r++) { a5k.forEach(x => x * 2 + 1); s += 1; } return s; });
run("map100k", 100, n => { let s = 0; for (let r = 0; r < n; r++) s += a100k.map(x => x * 2 + 1)[99999]; return s; });
run("reduce100k", 100, n => { let s = 0; for (let r = 0; r < n; r++) s += a100k.reduce((acc, x) => acc + x, 0) % 100000; return s; });
