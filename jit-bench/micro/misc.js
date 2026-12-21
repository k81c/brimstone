function forOf(n) { const a = [1,2,3,4,5,6,7,8]; let s = 0; for (let i = 0; i < n; i++) for (const x of a) s += x; return s; }
function pushLoop(n) { let s = 0; for (let i = 0; i < n; i++) { const a = []; a.push(i); a.push(i+1); s += a[0] + a[1]; } return s; }
function mathLoop(n) { let s = 0; for (let i = 0; i < n; i++) s += Math.floor(i * 1.5) + Math.abs(-i); return s; }
function concatLoop(n) { let s = ""; for (let i = 0; i < n; i++) s = "x" + (i & 7); return s.length; }
function keysLoop(n) { const o = {a:1,b:2,c:3}; let s = 0; for (let i = 0; i < n; i++) s += Object.keys(o).length; return s; }
for (const [name, fn, n] of [["forOf",forOf,200000],["push",pushLoop,200000],["math",mathLoop,500000],["concat",concatLoop,200000],["keys",keysLoop,100000]]) {
  fn(1000);
  let best = 1e9, r;
  for (let k = 0; k < 3; k++) { const t = Date.now(); r = fn(n); best = Math.min(best, Date.now() - t); }
  console.log(name, best, r);
}
