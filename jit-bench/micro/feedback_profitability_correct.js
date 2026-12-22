// Feedback-vector admission + measured-profitability trials:
// semantics must not depend on warmup, demotion, or re-trial.
function eq(a, b, what) {
  if (a !== b) throw Error(what + ": " + a + " !== " + b);
}
const oo = { a: 3, b: 5, c: 7 };
const leaves = [o => o.a + o.b + o.c, o => o.a * o.b - o.c, o => o.c + o.a * 2,
                o => o.b ^ o.c, o => o.a - o.b + o.c, o => o.c * o.a + o.b];
let s = 0;
for (let i = 0; i < 500000; i++) s += leaves[i % 6](oo);
eq(s, 5750000, "megamorphic leaves");
const go = { _x: 3, get x() { return this._x * 2 + 1; }, set x(v) { this._x = v; } };
s = 0;
for (let i = 0; i < 500000; i++) { go.x = i % 97; s += go.x; }
let expect = 0;
for (let i = 0; i < 500000; i++) expect += (i % 97) * 2 + 1;
eq(s, expect, "getter setter");
function conv(x) { return x + 1; }
s = 0;
for (let i = 0; i < 200000; i++) s += conv(i & 255);
eq(conv("5"), "51", "conversion");
s = 0;
for (let i = 0; i < 500000; i++) { s += Math.imul(i, 3); s ^= s >> 2; }
if (s === 0) throw Error("builtin loop");
function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
eq(fib(22), 17711, "fib");
console.log("feedback_profitability_correct ok", s);
