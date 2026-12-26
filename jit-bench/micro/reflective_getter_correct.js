// Inlined f.call, f.apply and getters, compared with values that do not
// depend on inlining. Hot loops run long enough for plans to mature.
let fails = 0;
function eq(got, want, name) {
  if (!Object.is(got, want) && fails++ < 20) console.log("FAIL", name, String(got), String(want));
}
const N = 400;
const strictThis = Function("'use strict'; return this;"), sloppyThis = Function("return this;");
const root = sloppyThis();
function sameThis(o) { return this === o; }
function plus(a, b) { return a + b; }
function writes(a, b) { a = a + 1; b = a * 2; return b; }
function second(a, b) { return b; }
const add3 = (a, b, c) => a + b + c;

// Receiver conversion through every way of calling.
Number.prototype.me = sloppyThis; Number.prototype.strictMe = strictThis;
String.prototype.me = sloppyThis; Boolean.prototype.sameThis = sameThis;
Object.defineProperty(Number.prototype, "sloppyGet", { get: sloppyThis, configurable: true });
Object.defineProperty(Number.prototype, "strictGet", { get: strictThis, configurable: true });
for (let i = 0; i < N; i++) {
  eq(typeof (5).me(), "object", "method number"); eq((5).strictMe(), 5, "method strict");
  eq(typeof "a".me(), "object", "method string"); eq(true.sameThis(true), false, "method bool");
  eq(typeof (5).sloppyGet, "object", "getter number"); eq((5).strictGet, 5, "getter strict");
  eq(typeof sloppyThis.call(5), "object", "call number"); eq(strictThis.call(5), 5, "call strict");
  eq(sloppyThis.call(null), root, "call null"); eq(strictThis.call(null), null, "call strict null");
  eq(sloppyThis.call(undefined), root, "call undefined"); eq(strictThis.call(undefined), undefined, "strict undefined");
  eq(sloppyThis.apply(null, []), root, "apply null"); eq(strictThis.apply("x", [1]), "x", "apply strict");
  eq(sloppyThis.call(), root, "call no args"); eq(strictThis.call(), undefined, "strict no args");
}
delete Number.prototype.me; delete Number.prototype.strictMe; delete String.prototype.me; delete Boolean.prototype.sameThis;
delete Number.prototype.sloppyGet; delete Number.prototype.strictGet;

// Argument mapping, type changes and missing arguments.
const kinds = [1, 1.5, "s", null, undefined, true, 2147483647, -0];
for (let i = 0; i < N * 4; i++) {
  const a = kinds[i % 8], b = kinds[(i >> 3) % 8];
  eq(plus.call(null, a, b), a + b, "call plus"); eq(plus.apply(null, [a, b]), a + b, "apply plus");
  eq(second.call(null, a), undefined, "call missing"); eq(second.apply(null, [a]), undefined, "apply missing");
  eq(second.call(a, b, a, 9), a, "call extra"); eq(add3.apply(null, [i, 1, 2]), i + 3, "arrow apply");
}
const shared = [3, 4];
for (let i = 0; i < N; i++) { eq(writes.apply(null, shared), 8, "apply writes"); eq(shared[0] + "," + shared[1], "3,4", "array kept"); }
let left = 3; for (let i = 0; i < N; i++) { eq(writes.call(null, left, 4), 8, "call writes"); eq(left, 3, "slot kept"); }

// One site with changing arrays, targets and callees.
function applyTo(f, t, a) { return f.apply(t, a); }
function callTo(f, t, a, b) { return f.call(t, a, b); }
const count = function () { return arguments.length; };
for (let i = 0; i < N; i++) eq(applyTo(plus, null, [1, 2]), 3, "warm");
for (let i = 0; i < N; i++) {
  eq(applyTo(plus, null, [1]), NaN, "shorter"); eq(applyTo(plus, null, [1, 2, 3, 4, 5]), 3, "longer");
  eq(applyTo(plus, null, { length: 2, 0: 5, 1: 6 }), 11, "array-like"); eq(applyTo(plus, null, new Uint8Array([7, 8])), 15, "typed");
  eq(applyTo(count, null, null), 0, "null args"); eq(applyTo(count, null, undefined), 0, "undefined args");
  eq(applyTo(plus.bind(null, 10), null, [1]), 11, "bound"); eq(applyTo(Math.max, null, [1, 9, 3]), 9, "builtin");
  eq(applyTo(new Proxy(plus, {}), null, [1, 2]), 3, "proxy");
}
Array.prototype[1] = 40;
for (let i = 0; i < N; i++) eq(applyTo(plus, null, [2, , ]), 42, "trailing hole");
for (let i = 0; i < N; i++) { const h = [2, 0]; delete h[1]; eq(applyTo(plus, null, h), 42, "hole on prototype"); }
delete Array.prototype[1];
class K { constructor() {} }
for (let i = 0; i < N; i++) {
  eq(callTo(plus, null, i, 1), i + 1, "call site");
  let e = null; try { callTo(K, null, 1, 2); } catch (x) { e = x; } eq(e instanceof TypeError, true, "class");
  e = null; try { callTo(5, null, 1, 2); } catch (x) { e = x; } eq(e instanceof TypeError, true, "not callable");
}
const own = function (a, b) { return a - b; }; own.call = () => "own call"; own.apply = () => "own apply";
for (let i = 0; i < N; i++) { eq(callTo(own, null, 5, 2), "own call", "own call"); eq(applyTo(own, null, [5, 2]), "own apply", "own apply"); }
for (let i = 0; i < N; i++) eq(Function.prototype.call.call(plus, null, 1, 2), 3, "call.call");
const originalCall = Function.prototype.call;
Function.prototype.call = function () { return "patched"; }; eq(callTo(plus, null, 1, 2), "patched", "patched call");
Function.prototype.call = originalCall; eq(callTo(plus, null, 1, 2), 3, "restored call");

// Side effects happen once per call, and exceptions keep their identity.
let hits = 0; const bump = d => { hits += d; return hits; }, boom = new Error("boom");
function maybe(x) { if (x === 7) throw boom; return x; }
for (let i = 0; i < N; i++) { eq(bump.call(null, 1), 2 * i + 1, "bump call"); eq(bump.apply(null, [1]), 2 * i + 2, "bump apply"); }
for (let i = 0; i < N; i++) {
  let e = null; try { maybe.call(null, i % 8); } catch (x) { e = x; } eq(e, i % 8 === 7 ? boom : null, "throw call");
  e = null; try { maybe.apply(null, [i % 8]); } catch (x) { e = x; } eq(e, i % 8 === 7 ? boom : null, "throw apply");
}
const convert = { valueOf() { hits++; return 5; } }; hits = 0;
for (let i = 0; i < N; i++) { eq(plus.call(null, convert, 1), 6, "coerce"); eq(plus.apply(null, [convert, 1]), 6, "coerce"); }
eq(hits, 2 * N, "coerced once");

// Getters.
class P {
  constructor(x, y) { this.x = x; this.y = y; }
  get sum() { return this.x + this.y; } get half() { return this.x * 0.5; }
  get me() { return this; } get big() { return this.x > 5 ? this.y : -this.y; }
  get reads() { return ++reads; } set both(v) {} set only(v) {}
}
class Q extends P { get sum() { return super.sum * 10; } }
class R extends P {}
let reads = 0;
const p = new P(3, 4), r = new R(6, 7), q = new Q(1, 2), sumOf = o => o.sum;
function chain(o) { o = o.me; return o.me.x; }
for (let i = 0; i < N; i++) {
  eq(p.sum, 7, "sum"); eq(p.half, 1.5, "half"); eq(p.me, p, "me"); eq(p.big, -4, "big"); eq(r.big, 7, "big2");
  eq(p.reads + p.reads, 4 * i + 3, "two reads in one expression"); eq(p.only, undefined, "setter only"); eq(chain(p), 3, "same register");
  eq(sumOf(p), 7, "one shape");
}
for (let i = 0; i < N; i++) { eq(sumOf(p), 7, "poly p"); eq(sumOf(r), 13, "poly r"); eq(sumOf(q), 30, "poly q"); eq(sumOf({ sum: i }), i, "data"); }
p.x = "a"; for (let i = 0; i < 50; i++) eq(sumOf(p), "a4", "type change"); p.x = 3;
const saved = Object.getOwnPropertyDescriptor(P.prototype, "sum");
function hot() { for (let i = 0; i < N; i++) eq(p.sum, 7, "hot"); }
hot();
Object.defineProperty(P.prototype, "sum", { get() { return "new"; }, configurable: true }); eq(sumOf(p), "new", "redefined getter");
for (let i = 0; i < 20; i++) eq(p.sum, "new", "redefined getter");
Object.defineProperty(P.prototype, "sum", { value: "data", configurable: true }); eq(sumOf(p), "data", "getter to data");
Object.defineProperty(P.prototype, "sum", { get: undefined, set() {}, configurable: true }); eq(sumOf(p), undefined, "getter removed");
Object.defineProperty(P.prototype, "sum", saved); hot();
Object.defineProperty(p, "sum", { value: "own", configurable: true }); eq(sumOf(p), "own", "shadowed"); delete p.sum; hot();
delete P.prototype.sum; eq(sumOf(p), undefined, "deleted"); Object.defineProperty(P.prototype, "sum", saved); hot();
const moved = new P(1, 1); for (let i = 0; i < N; i++) eq(moved.sum, 2, "before setPrototypeOf");
Object.setPrototypeOf(moved, { get sum() { return this.x + 100; } }); for (let i = 0; i < N; i++) eq(moved.sum, 101, "after setPrototypeOf");
const lit = { a: 1, get b() { return this.a + 1; }, get t() { if (this.a === 9) throw boom; return this.a; } };
for (let i = 0; i < N; i++) { lit.a = i; eq(lit.b, i + 1, "own getter"); let e = null; try { lit.t; } catch (x) { e = x; } eq(e, i === 9 ? boom : null, "throwing getter"); }
for (let i = 0; i < N; i++) { let v = lit; v = v.b; eq(v, N, "result over receiver"); }
const fnGetter = Object.defineProperty({}, "g", { get: plus.bind(null, 1, 2) }), proxied = Object.defineProperty({}, "g", { get: new Proxy(() => 8, {}) });
for (let i = 0; i < N; i++) { eq(fnGetter.g, 3, "bound getter"); eq(proxied.g, 8, "proxy getter"); }

// Collections move closures, shapes and arrays between uses.
let total = 0;
for (let i = 0; i < 20000; i++) {
  const box = new P(i & 7, [i, i].length);
  total += box.sum + plus.call(null, i & 3, 1) + plus.apply(null, [i & 1, 1]);
}
eq(total, 20000 * (3.5 + 2 + 1.5 + 1 + 0.5 + 1), "gc");
if (fails) throw Error("reflective_getter_correct: " + fails + " failures");
console.log("reflective_getter_correct OK");
