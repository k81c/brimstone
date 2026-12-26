// Private element access and instanceof, compared with values that do not
// depend on caching or inlining.
let fails = 0;
function eq(got, want, name) {
  if (!Object.is(got, want) && fails++ < 20) console.log("FAIL", name, String(got), String(want));
}
function threw(f) { try { f(); } catch (e) { return e instanceof TypeError; } return false; }
const N = 400;
const boom = new Error("boom");

class P {
  #x; #y = 2.5; #log = []; static #count = 0; static { P.count = () => P.#count; }
  constructor(x) { this.#x = x; P.#count++; }
  get() { return this.#x; } set(v) { this.#x = v; } y() { return this.#y; }
  post() { return this.#x++; } pre() { return ++this.#x; } add(v) { this.#x += v; return this.#x; }
  swap(o) { const t = this.#x; this.#x = o.#x; o.#x = t; } same(o) { return this.#x === o.#x; }
  static read(o) { return o.#x; } static write(o, v) { return o.#x = v; } static has(o) { return #x in o; }
  static hasOr(o, k) { return k in o; }
  #m(a) { return this.#x + a; } call(a) { return this.#m(a); } static m(o) { return o.#m; }
  static setM(o) { o.#m = 1; }
  get #g() { return this.#x * 2; } set #g(v) { this.#x = v / 2; } get #only() { return ++reads; } set #sink(v) {}
  static g(o) { return o.#g; } static setG(o, v) { o.#g = v; } static only(o) { return o.#only + o.#only; }
  static setOnly(o) { o.#only = 1; } static sink(o) { return o.#sink; }
  get #bad() { if (this.#x === 7) throw boom; return this.#x; } static bad(o) { return o.#bad; }
  cond(v) { if (v > 5) this.#x = v; else this.#y = v; return this.#x; } push(v) { this.#log.push(v); return this.#log.length; }
}
class Q extends P { #x = "q"; own() { return this.#x; } static hasQ(o) { return #x in o; } }
let reads = 0;
const p = new P(1), q = new Q(10);
for (let i = 0; i < N; i++) {
  p.set(i); eq(p.get(), i, "get"); eq(P.read(p), i, "static get"); eq(p.y(), 2.5, "other field");
  eq(p.post(), i, "post"); eq(p.pre(), i + 2, "pre"); eq(p.add(0.5), i + 2.5, "add"); eq(P.write(p, "s"), "s", "write");
  eq(p.add(i), "s" + i, "type change"); p.set(i); eq(p.call(1), i + 1, "method"); eq(P.m(p), P.m(q), "one method");
  eq(P.g(p), i * 2, "getter"); P.setG(p, 8); eq(p.get(), 4, "setter"); eq(P.only(p), 4 * i + 3, "getter runs twice");
  eq(threw(() => P.sink(p)), true, "read of setter"); eq(threw(() => P.setOnly(p)), true, "write of getter");
  eq(threw(() => P.setM(p)), true, "write of method"); eq(P.count(), 2, "static private");
  let e = null; p.set(i % 8); try { P.bad(p); } catch (x) { e = x; } eq(e, i % 8 === 7 ? boom : null, "throwing getter");
}
for (let i = 0; i < N; i++) {
  eq(P.read(q), 10, "subclass"); eq(q.own(), "q", "same name, other class"); eq(P.has(q), true, "in subclass");
  eq(Q.hasQ(q), true, "in Q"); eq(Q.hasQ(p), false, "not in Q"); eq(P.has(p), true, "in"); eq(P.has({}), false, "not in");
  eq(P.has([]), false, "not in array"); eq(threw(() => P.has(1)), true, "in primitive"); eq(P.hasOr({ a: 1 }, "a"), true, "string key");
  eq(P.hasOr([1], 0), true, "index key"); eq(P.hasOr({}, Symbol.iterator), false, "symbol key"); eq(P.hasOr([], Symbol.iterator), true, "inherited symbol");
  for (const o of [{}, [], 1, "s", null, undefined, new Proxy(p, {}), Object.create(p)]) {
    eq(threw(() => P.read(o)), true, "brand get"); eq(threw(() => P.write(o, 1)), true, "brand set"); eq(threw(() => P.prototype.get.call(o)), true, "brand method");
  }
  if (i > 60) break;
}
const a = new P(1), b = new P(2);
for (let i = 0; i < N; i++) { a.swap(b); eq(a.get(), i % 2 ? 1 : 2, "swap"); eq(a.same(b), false, "same"); eq(a.same(a), true, "same"); }
for (let i = 0; i < N; i++) { const o = new P(0); eq(o.cond(i % 10), i % 10 > 5 ? i % 10 : 0, "conditional store"); eq(o.y(), i % 10 > 5 ? 2.5 : i % 10, "conditional store"); eq(p.push(i), i + 1, "push"); }

// Every evaluation of a class makes its own private name.
function make(k) { return class { #v = k; get() { return this.#v; } bump() { return this.#v++; } get #w() { return this.#v; } w() { return this.#w; } static read(o) { return o.#v; } static has(o) { return #v in o; } }; }
const classes = [0, 1, 2, 3].map(make), objects = classes.map(c => new c);
for (let i = 0; i < N; i++) for (let j = 0; j < 4; j++) {
  eq(objects[j].get(), j + i, "class copy"); eq(classes[j].read(objects[j]), j + i, "class copy"); eq(objects[j].w(), j + i, "class copy getter"); eq(objects[j].bump(), j + i, "class copy");
  if (i < 60) { eq(classes[j].has(objects[(j + 1) & 3]), false, "other copy"); eq(threw(() => classes[j].read(objects[(j + 1) & 3])), true, "other copy"); eq(threw(() => objects[j].get.call(objects[(j + 1) & 3])), true, "other copy"); }
}
// Private names stamped on other objects: frozen, map mode, functions, prototypes, many fields.
class Stamp { constructor(o) { return o; } } class S extends Stamp { #a = 1; #b = 2; static sum(o) { return o.#a + o.#b; } static inc(o) { return o.#a += 1; } static has(o) { return #a in o; } }
const dict = {}; for (let i = 0; i < 300; i++) dict["k" + i] = i; for (let i = 0; i < 100; i++) delete dict["k" + i];
const wide = {}; for (let i = 0; i < 20; i++) wide["f" + i] = i;
const proto = { z: 1 }, child = Object.create(proto);
for (const o of [Object.freeze({ q: 1 }), dict, wide, function () {}, [1, 2], proto, new Proxy({}, {}), new Map, globalThis]) {
  eq(S.has(o), false, "before stamp"); new S(o); eq(threw(() => new S(o)), true, "stamped twice");
  for (let i = 0; i < N; i++) { eq(S.sum(o), i + 3, "stamped"); eq(S.inc(o), i + 2, "stamped"); eq(S.has(o), true, "stamped"); }
}
for (let i = 0; i < N; i++) { eq(S.has(child), false, "not inherited"); proto["n" + i] = i; eq(S.sum(proto), N + 3, "prototype grows"); }

// instanceof.
class A {} class B extends A {} class C extends B {} function F() {} const G = F.bind(null);
const isA = (o, c) => o instanceof c;
const list = [new A, new B, new C, new F, [], {}, function () {}, 1, "s", null, undefined, Object.create(null), Symbol.iterator, 1n];
const ctors = [A, B, C, F, G, Array, Object, Function];
const slow = (o, c) => { if ((typeof o !== "object" && typeof o !== "function") || o === null) return false; if (c === G) c = F; for (let q = Object.getPrototypeOf(o); q; q = Object.getPrototypeOf(q)) if (q === c.prototype) return true; return false; };
for (let i = 0; i < 60; i++) for (const c of ctors) for (const o of list) eq(isA(o, c), slow(o, c), "instanceof");
for (let i = 0; i < N; i++) { eq(list[2] instanceof A, true, "deep"); eq(list[0] instanceof C, false, "false"); eq(new Proxy(list[2], {}) instanceof A, true, "proxy"); eq(i instanceof A, false, "prim"); }
for (let i = 0; i < N; i++) eq(threw(() => isA({}, i % 2 ? {} : 1)), true, "bad right side");
let traps = 0; const trap = new Proxy({}, { getPrototypeOf() { traps++; return A.prototype; } });
for (let i = 0; i < N; i++) { eq(isA(trap, A), true, "trap"); eq(isA(Object.create(trap), B), false, "trap in chain"); } eq(traps, 2 * N, "trap count");
const f = new F; for (let i = 0; i < N; i++) eq(isA(f, F), true, "F"); const old = F.prototype;
F.prototype = {}; eq(isA(f, F), false, "prototype replaced"); F.prototype = old; eq(isA(f, F), true, "prototype restored");
F.prototype = 5; eq(threw(() => isA(f, F)), true, "prototype primitive"); eq(isA(1, F), false, "primitive first"); F.prototype = old;
Object.setPrototypeOf(f, A.prototype); eq(isA(f, F), false, "object moved"); eq(isA(f, A), true, "object moved");
Object.setPrototypeOf(B.prototype, null); eq(isA(list[2], A), false, "chain cut"); Object.setPrototypeOf(B.prototype, A.prototype); eq(isA(list[2], A), true, "chain restored");
for (let i = 0; i < N; i++) eq(isA({}, C), false, "before hasInstance");
Object.defineProperty(A, Symbol.hasInstance, { value: () => true, configurable: true }); eq(isA({}, C), true, "inherited hasInstance"); eq(isA(1, A), true, "own hasInstance"); eq(isA({}, F), false, "others");
delete A[Symbol.hasInstance]; eq(isA({}, C), false, "hasInstance removed");
Object.defineProperty(F, Symbol.hasInstance, { get() { hits++; return undefined; }, configurable: true }); var hits = 0; eq(isA(f, F), false, "getter hasInstance"); eq(hits, 1, "getter hasInstance"); delete F[Symbol.hasInstance];
Object.setPrototypeOf(F, { [Symbol.hasInstance]: () => "yes" }); eq(isA(1, F), true, "constructor moved"); Object.setPrototypeOf(F, null); eq(isA(1, F), false, "no hasInstance"); Object.setPrototypeOf(F, Function.prototype);
const arrow = () => {}; for (let i = 0; i < N; i++) { eq(threw(() => isA({}, arrow)), true, "arrow"); eq(isA(1, arrow), false, "arrow primitive"); eq(isA({}, new Proxy(A, {})), false, "proxy constructor"); }
// Collections between uses.
let total = 0;
for (let i = 0; i < 20000; i++) { const o = new P(i & 7), l = [o, o]; o.post(); if (l[1] instanceof P && P.has(l[0])) total += P.read(l[1]) + P.g(o); }
eq(total, 20000 * 4.5 * 3, "gc");
if (fails) throw Error("private_instanceof_correct: " + fails + " failures");
console.log("private_instanceof_correct OK");
