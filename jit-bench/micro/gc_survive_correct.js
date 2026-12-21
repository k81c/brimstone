// Correctness under frequent moving GCs with GC-surviving JIT
// identity: every IC kind, shadow guards, plans, fusion, dead
// functions (address reuse), shape/proto mutation after GC.
// Run: bs --jit --min-heap-size 4MB --max-heap-size 4MB, and
// --jit --jit-gc-stress. Throws on any mismatch.
function churn(n) {
  let t = 0;
  for (let i = 0; i < n; i++) {
    const o = { a: i, b: "s" + (i % 89), c: [i, i + 1] };
    t += o.a + o.c[1];
    if (t > 100000000) t %= 999983;
  }
  return t;
}
function check(name, got, want) {
  if (got !== want) throw new Error(name + ": " + got + " !== " + want);
}

// Own/proto/transition/global/typeof/primitive/builtin ICs.
let gval = 7;
function Base() { this.x = 1; }
Base.prototype.y = 2;
function reads(n) {
  let s = 0;
  const o = new Base();
  for (let i = 0; i < n; i++) {
    s += o.x + o.y + gval;
    o.x = i % 5;
    s += typeof o === "object" ? 1 : 0;
    s += (1.25).toFixed(1) === "1.3" ? 1 : 0;
    s += "abc".charCodeAt(1) % 7;
  }
  return s;
}
function transitions(n) {
  let s = 0;
  for (let i = 0; i < n; i++) {
    const o = {};
    o.a = i; o.b = i + 1; o.c = i + 2;
    s += o.a + o.b + o.c;
  }
  return s;
}
function strkeys(n) {
  let s = 0;
  const o = {};
  for (let i = 0; i < n; i++) {
    o["k" + (i % 20)] = i;
    s += o["k" + (i % 20)] % 89;
  }
  return s;
}
function mapset(n) {
  const m = new Map(); const st = new Set();
  let s = 0;
  for (let i = 0; i < n; i++) {
    m.set("k" + (i % 50), i);
    st.add(i % 50);
    s += m.get("k" + (i % 50)) % 89 + (st.has(i % 50) ? 1 : 0);
  }
  return s;
}
function iterators(n) {
  const a = [1, 2, 3, 4, 5];
  let s = 0;
  for (let r = 0; r < n; r++) for (const v of a) s += v;
  return s;
}
function inc(o) { o.x += 1; o.y += o.x; return o.y; }
function plans(n) {
  const o = { x: 0, y: 0 };
  let s = 0;
  for (let i = 0; i < n; i++) s += inc(o) % 89;
  const a = [];
  for (let i = 0; i < 100; i++) a.push(i);
  for (let r = 0; r < 20; r++) s += a.map((v) => v * 2 + 1)[99];
  const b = [];
  for (let i = 0; i < 80; i++) b.push((i * 37) % 101);
  b.sort((x, y) => x - y);
  s += b[79] + b[0];
  return s;
}
function poly(n) {
  const objs = [{ a: 1 }, { b: 2, a: 3 }, { c: 4, d: 5, a: 6 }, { e: 7, f: 8, g: 9, a: 10 }];
  let s = 0;
  for (let i = 0; i < n; i++) s += objs[i % 4].a;
  return s;
}

const expected = [
  reads(2000), transitions(2000), strkeys(2000), mapset(2000),
  iterators(2000), plans(4000), poly(4000),
];
for (let round = 0; round < 30; round++) {
  churn(8000);
  check("reads", reads(2000), expected[0]);
  check("transitions", transitions(2000), expected[1]);
  check("strkeys", strkeys(2000), expected[2]);
  check("mapset", mapset(2000), expected[3]);
  check("iterators", iterators(2000), expected[4]);
  check("plans", plans(4000), expected[5]);
  check("poly", poly(4000), expected[6]);
  // Mutate prototype/global between GCs: guards must invalidate.
  Base.prototype.y = 3;
  gval = 8;
  const mutated = reads(10);
  Base.prototype.y = 2;
  gval = 7;
  if (mutated === reads(10)) throw new Error("proto/global mutation invisible");
  // Dead functions then fresh ones (address reuse must not
  // false-hit admission/code of the dead).
  let dead = [];
  for (let k = 0; k < 30; k++) dead.push(eval(`(function(x){ return x + ${k}; })`));
  let ds = 0;
  for (const f of dead) for (let i = 0; i < 100; i++) ds += f(i);
  dead = null;
  churn(8000);
  let fresh = [];
  for (let k = 0; k < 30; k++) fresh.push(eval(`(function(x){ return x * 2 + ${k}; })`));
  let fs = 0;
  for (const f of fresh) for (let i = 0; i < 100; i++) fs += f(i);
  let wantFresh = 0;
  for (let k = 0; k < 30; k++) for (let i = 0; i < 100; i++) wantFresh += i * 2 + k;
  check("fresh-after-dead", fs, wantFresh);
}
console.log("gc_survive_correct ok", expected.join(","));
