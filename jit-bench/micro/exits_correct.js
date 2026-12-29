// Instructions that miss their fast path finish in a helper and stay in native code.
function check(actual, expected, name) {
  if (!Object.is(actual, expected)) throw new Error(name + ": " + String(actual) + " != " + String(expected));
}
let effects = 0;
const rope = (s) => { let r = s; for (let i = 0; i < 3; i++) r = r + "-0123456789"; return r; };
const object = { valueOf() { effects++; return 7; } };
const symbol = Symbol("s");
const VALUES = [
  0, -0, 1, 1.5, NaN, 7, "", "0", "1", "7", "abc", "ab" + "c", true, false, null, undefined, 0n, 7n, 10n ** 30n, 10n ** 30n + 1n,
  object, { valueOf() { return "abc"; } }, [], [1], symbol, Symbol("s"), rope("x"), rope("x"), rope("y"), rope("x").split("").join(""),
];
function all(a, b) {
  let bits = 0;
  if (a == b) bits += 1; if (a != b) bits += 2; if (a === b) bits += 4; if (a !== b) bits += 8;
  const loose = a == b, strict = a === b;
  return bits + (loose ? 16 : 0) + (strict ? 32 : 0);
}
// A second copy that never gets warm is the reference.
const reference = new Map();
for (const a of VALUES) for (const b of VALUES) {
  const cold = new Function("a", "b", "return (a == b ? 1 : 0) + (a != b ? 2 : 0) + (a === b ? 4 : 0) + (a !== b ? 8 : 0) + (a == b ? 16 : 0) + (a === b ? 32 : 0);");
  reference.set(a, (reference.get(a) || new Map()).set(b, cold(a, b)));
}
for (let round = 0; round < 60; round++)
  for (const a of VALUES) for (const b of VALUES) check(all(a, b), reference.get(a).get(b), "compare " + String(typeof a) + " " + String(typeof b));
check(effects > 1000, true, "valueOf ran");
const thrower = { valueOf() { throw new RangeError("v"); } };
function compareCaught(a, b) { let step = 0; try { step = 1; if (a == b) step = 2; step = 3; } catch (e) { return e.message + step; } return step; }
for (let i = 0; i < 500; i++) { check(compareCaught(i, 5), 3, "no throw"); check(compareCaught(thrower, 5), "v1", "throw"); }

// Reads: accessors, missing properties, primitives, proxies, many shapes.
class Base { get twice() { effects++; return this.v * 2; } set twice(x) { this.v = x; } method() { return this.v; } }
class Derived extends Base { constructor(v) { super(); this.v = v; } }
const shapes = [];
for (let i = 0; i < 20; i++) { const o = new Derived(i); o["p" + i] = i; shapes.push(o); }
const nullProto = Object.assign(Object.create(null), { v: 3, twice: 6, method: undefined });
const proxy = new Proxy({ v: 4 }, { get(t, k) { return k === "twice" ? 8 : t[k]; } });
const frozen = Object.freeze({ v: 5, twice: 10 });
const bag = {}; for (let i = 0; i < 300; i++) bag["k" + i] = i; bag.v = 6; bag.twice = 12;
const receivers = [...shapes, nullProto, proxy, frozen, bag];
function read(o) { const t = o.twice; const v = o.v; return t === v * 2 ? (o.missing === undefined ? 1 : 2) : 3; }
for (let i = 0; i < 6000; i++) check(read(receivers[i % receivers.length]), 1, "read");
function lengths(o) { return o.length; }
const SIZED = [[1, 2, 3], "four", { length: 5 }, new Uint8Array(6), function (a, b) {}, new String("seven77"), rope("a"), new Array(100)];
const SIZES = [3, 4, 5, 6, 2, 7, 34, 100];
for (let i = 0; i < 4000; i++) check(lengths(SIZED[i % 8]), SIZES[i % 8], "length");
function primitive(x) { return x.toString(); }
const PRIMITIVES = [1, 1.5, true, "s", 12n, symbol];
for (let i = 0; i < 3000; i++) check(primitive(PRIMITIVES[i % 6]), ["1", "1.5", "true", "s", "12", "Symbol(s)"][i % 6], "primitive");
function nullish(o) { try { return o.x; } catch (e) { return e instanceof TypeError; } }
for (let i = 0; i < 1000; i++) check(nullish(i % 2 ? null : undefined), true, "nullish");

// The prototype changes under a read that has its shapes in place.
function viaPrototype(o) { return o.method(); }
const first = new Derived(1);
for (let i = 0; i < 1000; i++) check(viaPrototype(first), 1, "before");
Base.prototype.method = function () { return -this.v; };
for (let i = 0; i < 1000; i++) check(viaPrototype(first), -1, "replaced");
Derived.prototype.method = function () { return "derived"; };
for (let i = 0; i < 1000; i++) check(viaPrototype(first), "derived", "shadowed");
delete Derived.prototype.method;
for (let i = 0; i < 1000; i++) check(viaPrototype(first), -1, "deleted");
first.method = () => "own";
for (let i = 0; i < 1000; i++) check(viaPrototype(first), "own", "own");

// A getter that collects, throws, or changes the object it is read from.
const churning = { get g() { const a = []; for (let i = 0; i < 300; i++) a.push({ i }); return a.length; } };
function readTwice(o) { const a = { mark: 1 }; const s = o.g + o.g; return s + a.mark; }
for (let i = 0; i < 600; i++) check(readTwice(churning), 601, "getter allocates");
let count = 0;
const changing = { get c() { count++; if (count % 50 === 0) { changing["n" + count] = 1; } return count; } };
function readChange(o) { const a = o.c; const b = o.c; return b - a; }
for (let i = 0; i < 1000; i++) check(readChange(changing), 1, "getter runs every time");

// Stores: own, new and inherited properties, setters, frozen objects, many shapes.
let sets = 0;
class Holder { constructor(v) { this.a = v; this.b = v + 1; this.c = v + 2; this.d = v + 3; this.e = v + 4; this.f = v + 5; } }
class Setter { set a(x) { sets++; this.stored = x; } get a() { return this.stored; } }
function store(o, x) { o.a = x; return o.a; }
const targets = [];
for (let i = 0; i < 12; i++) { const o = i % 2 ? {} : new Holder(i); o["q" + i] = i; targets.push(o); }
targets.push(new Setter(), Object.create({ a: 1 }), Object.assign(Object.create(null), { a: 0 }), [1, 2], function () {});
for (let i = 0; i < 6000; i++) check(store(targets[i % targets.length], i), i, "store");
check(sets > 300, true, "setter ran");
for (let i = 0; i < 800; i++) {
  const h = new Holder(i); check(h.a + h.f, 2 * i + 5, "constructed"); check(Object.keys(h).join(""), "abcdef", "order");
  const fresh = {}; store(fresh, i); check(JSON.stringify(fresh), '{"a":' + i + "}", "added");
  const wide = {}; for (const k of ["m", "n", "o", "p", "q", "r", "s", "t", "u", "v"]) wide[k] = i; store(wide, i); check(wide.a, i, "external");
}
const icy = Object.freeze({ a: 1 });
for (let i = 0; i < 500; i++) check(store(icy, i), 1, "frozen");
function strictStore(o, x) { "use strict"; try { o.a = x; return "stored"; } catch (e) { return e.constructor.name; } }
for (let i = 0; i < 1500; i++) check(strictStore([icy, {}, 5][i % 3], i), ["TypeError", "stored", "TypeError"][i % 3], "strict store");
// An inherited setter appears while objects still take the transition.
function grow() { const o = {}; o.late = 1; return o; }
for (let i = 0; i < 1000; i++) check(Object.keys(grow()).length, 1, "transition");
let late = 0;
Object.defineProperty(Object.prototype, "late", { set() { late++; }, configurable: true });
for (let i = 0; i < 1000; i++) check(Object.keys(grow()).length, 0, "setter on the prototype");
check(late, 1000, "late setter"); delete Object.prototype.late;
for (let i = 0; i < 1000; i++) check(Object.keys(grow()).length, 1, "setter removed");

// Arithmetic outside and inside loops, on every kind of operand.
const NUMBERS = [0, -0, 1, -1, 2147483647, -2147483648, 0.5, -1.5, 1e300, -1e300, NaN, Infinity, -Infinity, 2 ** 53, "3", "x", "", true, null, undefined, { valueOf() { return 2; } }, { toString() { return "o"; } }, rope("n")];
const OPS = ["a + b", "a - b", "a * b", "a < b", "a <= b", "a > b", "a >= b", "a + 1", "a - 1", "a * 3"];
for (const op of OPS) {
  const once = new Function("a", "b", "return " + op + ";");
  const loop = new Function("a", "b", "let r; for (let i = 0; i < 2; i++) r = " + op + "; return r;");
  const expected = NUMBERS.map((a) => NUMBERS.map((b) => new Function("a", "b", "return " + op + ";")(a, b)));
  for (let round = 0; round < 12; round++) NUMBERS.forEach((a, i) => NUMBERS.forEach((b, j) => {
    check(once(a, b), expected[i][j], op); check(loop(a, b), expected[i][j], op + " in a loop");
  }));
}
function chain(a, b, c) { return a + "/" + b + "/" + c; }
for (let i = 0; i < 1500; i++) check(chain(i, NUMBERS[i % 14], "z"), [i, String(NUMBERS[i % 14]), "z"].join("/"), "chain");
function truth(x) { if (x) return !x ? 3 : 1; return !x ? 0 : 2; }
const TRUTHS = [0, -0, NaN, "", null, undefined, false, 0n, 1, -1, 0.5, "0", rope("t"), true, 1n, {}, [], symbol, () => 0];
for (let i = 0; i < 3800; i++) check(truth(TRUTHS[i % 19]), i % 19 < 8 ? 0 : 1, "truth");

// Builtins and functions of the program that share one call site.
function callOne(o, m, x) { return o[m](x); }
function callChar(s, i) { return s.charCodeAt(i); }
function callPush(a, x) { return a.push(x); }
function callPop(a) { return a.pop(); }
function callMath(m, x) { return m.floor(x); }
const fake = { charCodeAt(i) { return -i; }, push(x) { return "p" + x; }, pop() { return "q"; }, floor(x) { return "f"; } };
const STRINGS = ["abc", "h\u00e9llo", "\u3042\u3044", "", rope("r")];
for (let i = 0; i < 4000; i++) {
  const s = STRINGS[i % 5], k = (i % 9) - 2;
  check(callChar(s, k), k >= 0 && k < s.length ? s.charCodeAt(k) : NaN, "charCodeAt"); if (i % 7 === 0) check(callChar(fake, 2), -2, "fake charCodeAt");
  const a = [1, , 3]; a.length = i % 4; const n = a.length;
  check(callPush(a, i), n + 1, "push"); check(callPop(a), i, "pop"); check(a.length, n, "length");
  if (i % 11 === 0) { check(callPush(fake, 1), "p1", "fake push"); check(callPop(fake), "q", "fake pop"); check(callPop([]), undefined, "pop empty"); }
  const x = [i, -i, i + 0.5, -i - 0.5, NaN, Infinity, 1e20, -0.2, 0.2, -0][i % 10];
  check(callMath(Math, x), Reflect.apply(Math.floor, null, [x]), "floor"); if (i % 13 === 0) check(callMath(fake, 1), "f", "fake floor");
}
const sealed = Object.freeze([1]);
for (let i = 0; i < 300; i++) { let threw = false; try { callPush(sealed, 1); } catch (e) { threw = e instanceof TypeError; } check(threw, true, "push to frozen"); }
console.log("ok");
