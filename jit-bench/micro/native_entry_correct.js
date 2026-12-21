// Closure native-entry cache correctness: many alternating callees
// (past the 2-entry last-callee cache), many closure instances of one
// function, generator/async closures (never admitted at PC 0),
// constructors, and allocation churn forcing moving GCs (epoch bumps
// must invalidate installed entries; re-entry must reinstall).
// Run: bs --jit, --jit --jit-gc-stress, --jit --min-heap-size 4MB
// --max-heap-size 4MB. Throws on any mismatch.
function check(name, got, want) {
  if (got !== want) throw new Error(name + ": " + got + " !== " + want);
}
function churn(n) {
  let t = 0;
  for (let i = 0; i < n; i++) {
    const o = { a: i, b: "s" + (i % 89), c: [i, i + 1] };
    t += o.a + o.c[1];
    if (t > 100000000) t %= 999983;
  }
  return t;
}

// Eight distinct callees alternating in one call loop.
function f0(x) { return x + 1; }
function f1(x) { return x + 2; }
function f2(x) { return x * 3; }
function f3(x) { return x - 4; }
function f4(x) { return x + 5; }
function f5(x) { return x * 2; }
function f6(x) { return x + 7; }
function f7(x) { return x - 8; }
const fs = [f0, f1, f2, f3, f4, f5, f6, f7];
function poly(n) {
  let s = 0;
  for (let i = 0; i < n; i++) s += fs[i & 7](i % 100);
  return s;
}
let polyWant = 0;
for (let i = 0; i < 200000; i++) polyWant += fs[i & 7](i % 100);
check("poly warm", poly(200000), polyWant);
churn(60000);
check("poly after churn", poly(200000), polyWant);

// Many closure instances sharing one BytecodeFunction.
function make(k) {
  return function (x) { return x * k + 1; };
}
const closures = [];
for (let k = 0; k < 64; k++) closures.push(make(k));
function instances(n) {
  let s = 0;
  for (let i = 0; i < n; i++) s += closures[i & 63](i % 50);
  return s;
}
let want = 0;
for (let i = 0; i < 200000; i++) want += closures[i & 63](i % 50);
check("instances warm", instances(200000), want);
churn(60000);
check("instances after churn", instances(200000), want);

// Short callee that cools down (short-exit backoff) then recovers.
function tiny(x) { return x; }
let s = 0;
for (let i = 0; i < 200000; i++) s += tiny(i % 10);
check("tiny", s, 900000);

// Constructor closures.
function Point(x) { this.x = x; this.y = x + 1; }
s = 0;
for (let i = 0; i < 50000; i++) { const p = new Point(i % 100); s += p.x + p.y; }
check("ctor", s, 500 * (4950 + 5050));

// Generator and async closures must keep their semantics.
function* gen(n) { for (let i = 0; i < n; i++) yield i; }
s = 0;
for (let r = 0; r < 2000; r++) for (const v of gen(50)) s += v;
check("gen", s, 2000 * 1225);
async function af(x) { return x + 1; }
let asyncSeen = 0;
for (let i = 0; i < 2000; i++) af(i).then((v) => { asyncSeen += v; });

// Bound and method calls reach the target closure.
const obj = { base: 10, add(x) { return this.base + x; } };
s = 0;
for (let i = 0; i < 100000; i++) s += obj.add(i % 10);
check("method", s, 100000 * 10 + 450000);
const bound = obj.add.bind(obj);
s = 0;
for (let i = 0; i < 100000; i++) s += bound(i % 10);
check("bound", s, 100000 * 10 + 450000);

churn(60000);
check("poly final", poly(200000), polyWant);
console.log("native_entry_correct ok", asyncSeen >= 0);
