// Compiled code survives collections: everything it refers to has moved.
function check(actual, expected, name) {
  if (!Object.is(actual, expected)) throw new Error(name + ": " + String(actual) + " != " + String(expected));
}
let sink;
// Enough garbage for at least one collection in a small heap.
const collect = typeof gc === "function" ? gc : typeof gc === "object" ? () => gc.run() : function collect() { for (let i = 0; i < 60; i++) { sink = []; for (let k = 0; k < 2000; k++) sink.push({ k, s: "g" + k, a: [k] }); } };
function pad(x) { let s = x | 0; for (let i = 0; i < 3; i++) s = (s * 3 + i) | 0; return s; }

class Base { constructor(v) { this.v = v; } method() { pad(1); return this.v; } get got() { pad(1); return this.v + 1; } small() { return this.v; } static make(v) { pad(v); return new Base(v); } }
class Derived extends Base { #p = 5; constructor(v) { super(v); this.w = v * 2; } method() { pad(1); return super.method() + this.w; } priv() { return this.#p; } }
const wide = (v) => { const o = {}; for (let i = 0; i < 12; i++) o["f" + i] = v + i; return o; };
const key = Symbol("key"), CONST = "constant", big = 12n;
let binding = 1; globalThis.globalValue = 7;
const shapes = []; for (let i = 0; i < 7; i++) shapes.push(Object.assign({ ["x" + i]: i }, { v: i }));

function reads(o) { return o.v; }
function writes(o, x) { o.v = x; return o.v; }
function adds(x) { const o = {}; o.one = x; o.two = x + 1; o.three = o.one + o.two; return o; }
function external(o) { return o.f11 + o.f0; }
function calls(o) { return o.method(); }
function smalls(o) { return o.small() + o.small(); }
function getters(o) { return o.got; }
function privates(o) { return o.priv(); }
function globals() { return globalValue + binding; }
function strings(s) { return s.length + s.charCodeAt(0) + (s === CONST ? 1 : 0); }
function arrays(a, x) { a.push(x); return a.pop() + a.length; }
function constants() { return CONST; }
function inlinesConstant() { return constants() + constants(); }
function reflect(o, x) { return Base.prototype.method.call(o) + Base.prototype.method.apply(o, [x]); }
function builtins(m, x) { return Math.floor(x + 0.5) + (m.has(x) ? 1 : 0); }
function callbacks(a) { return a.map((x) => x + 1).filter((x) => x & 1).reduce((x, y) => x + y, 0); }
function sorts(a) { return a.slice().sort((x, y) => x - y).join(); }
function loops(n) { let s = 0; for (let i = 0; i < n; i++) { s = (s + reads(shapes[i % 7]) + binding) | 0; } return s; }
function closures(n) { let c = n; const f = () => { pad(c); return ++c; }; return f() + f(); }
function catches(x) { try { if (x & 1) throw new Base(x); return x; } catch (e) { return e.method(); } }
function* generates(x) { yield x; yield x + 1; }
function keyed(o, k) { return o[k]; }
function regexps(s) { return /b+/.exec(s)[0].length + s.replace(/b/g, "x").length; }
function switches(k) { switch (k) { case "a": return 1; case CONST: return 2; case key: return 3; case big: return 4; default: return 0; } }

const base = new Base(3), derived = new Derived(4), wides = wide(10), map = new Map([[1, 1]]), list = [5, 3, 8, 1];
function everything(i) {
  check(reads(base), 3, "read"); check(reads(shapes[i % 7]), i % 7, "polymorphic read"); check(writes({ v: 0 }, i), i, "write");
  check(JSON.stringify(adds(i)), '{"one":' + i + ',"two":' + (i + 1) + ',"three":' + (2 * i + 1) + "}", "transitions"); check(external(wides), 31, "external");
  check(calls(base), 3, "method"); check(calls(derived), 12, "super method"); check(smalls(base), 6, "inlined method"); check(getters(base), 4, "getter"); check(getters(derived), 5, "inherited getter");
  check(privates(derived), 5, "private"); check(globals(), 7 + binding, "global"); check(strings(CONST), 108, "string"); check(arrays([1], i), i + 1, "array");
  check(inlinesConstant(), "constantconstant", "inlined constant"); check(reflect(base, 1), 6, "reflective"); check(builtins(map, 1), 2, "builtins"); check(callbacks(list), 9, "callbacks"); check(sorts(list), "1,3,5,8", "sort");
  check(loops(14), 42 + 14 * binding, "loop"); check(closures(i), 2 * i + 3, "closure"); check(catches(i), i, "catch"); check([...generates(i)].join(), i + "," + (i + 1), "generator");
  check(keyed({ [key]: i, v: 1 }, key), i, "symbol key"); check(regexps("abbc"), 6, "regexp"); check(switches(["a", CONST, key, big, "z"][i % 5]), [1, 2, 3, 4, 0][i % 5], "switch"); check(Base.make(i).v, i, "static");
}
for (let round = 0; round < 6; round++) {
  for (let i = 0; i < 300; i++) everything(i);
  collect();
  for (let i = 0; i < 3; i++) everything(i);
  binding++;
}

// What the code assumes changes between, and right after, collections.
Base.prototype.method = function () { pad(1); return -this.v; }; collect();
for (let i = 0; i < 300; i++) { check(calls(base), -3, "replaced method"); check(calls(derived), 4, "replaced super method"); check(reflect(new Base(2), 1), -4, "replaced reflective"); }
collect(); Object.defineProperty(Base.prototype, "got", { get() { pad(1); return "again"; }, configurable: true });
for (let i = 0; i < 300; i++) check(getters(base), "again", "replaced getter");
collect(); base.method = () => "own"; for (let i = 0; i < 300; i++) check(calls(base), "own", "own method");
collect(); Object.setPrototypeOf(derived, { method() { return "proto"; }, got: 1 }); for (let i = 0; i < 300; i++) { check(calls(derived), "proto", "new prototype"); check(getters(derived), 1, "new prototype value"); }
collect(); globalThis.globalValue = 100; for (let i = 0; i < 300; i++) check(globals(), 100 + binding, "changed global");
collect(); Object.defineProperty(Object.prototype, "two", { set(x) { this.hidden = x; }, configurable: true });
for (let i = 0; i < 300; i++) check(Object.keys(adds(i)).join(), "one,hidden,three", "setter on the prototype"); delete Object.prototype.two;
for (let i = 0; i < 300; i++) check(Object.keys(adds(i)).join(), "one,two,three", "setter removed");

// A collection below many compiled callers, whose code moves while it waits.
function nest(n, o) { const mine = { n }; if (n === 0) { collect(); return calls(o); } const r = nest(n - 1, o); check(mine.n, n, "live"); return r + reads(o); }
const nested = new Base(1); for (let i = 0; i < 8; i++) check(nest(20, nested), 19, "nested");
function loopCollect(o) { let s = 0; for (let i = 0; i < 3000; i++) { s += reads(o) + smalls(o); if (i % 1000 === 500) collect(); } return s; }
check(loopCollect(new Base(2)), 18000, "loop");
// Short-lived functions between collections, whose addresses are used again.
for (let r = 0; r < 12; r++) {
  const f = new Function("o", "let s = " + r + "; for (let i = 0; i < 4; i++) s += o.v; return s;"), g = new Function("o", "return o.v + " + r + ";");
  for (let i = 0; i < 200; i++) { check(f({ v: i }), 4 * i + r, "short-lived"); check(g({ a: 1, v: i }), i + r, "short-lived small"); } collect();
}
console.log("ok");
