function sum(a, n) { let s = 0; for (let i = 0; i < n; i++) for (const x of a) s += x ?? 1; return s; }
console.log(sum([1,2,3,4,5,6,7,8], 200000));
console.log(sum([1,,3], 100000));
const b = [1,2,3];
let seen = [];
for (let i = 0; i < 1000; i++) { seen = []; for (const x of b) { seen.push(x); if (x === 2) b.push(4); } b.length = 3; }
console.log(seen.join(","));
const it = [10,20][Symbol.iterator]();
let out = [];
for (let i = 0; i < 1000; i++) { const r = it.next(); out.push(r.done ? "done" : r.value); }
console.log(out.slice(0,4).join(","));
let ks = 0; for (let i = 0; i < 50000; i++) for (const k of [9,8].keys()) ks += k;
console.log(ks);
let es = 0; for (let i = 0; i < 50000; i++) for (const [k,v] of [9,8].entries()) es += k + v;
console.log(es);
let ts = 0; const ta = new Int32Array([3,4,5]); for (let i = 0; i < 50000; i++) for (const x of ta) ts += x;
console.log(ts);
