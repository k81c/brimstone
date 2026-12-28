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
console.log("ok");
