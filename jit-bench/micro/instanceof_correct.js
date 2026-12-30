// `instanceof` without allocations, code units of deep ropes, and loops whose
// numbers are integers now and then.
let failures = 0;
function check(name, actual, expected) {
  if (actual !== expected) { failures++; console.log("FAIL", name, String(actual), String(expected)); }
}
function thrown(f) { try { f(); return "none"; } catch (e) { return e.constructor.name; } }
function is(o, c) { return o instanceof c; }

function F() {}
class A {}
class B extends A {}
class H { static [Symbol.hasInstance](v) { return v === 7; } }
class HH extends H {}
function round() {
  const bound = F.bind(null), boundTwice = bound.bind(1);
  const lazy = function () {}, arrow = () => {}, own = function () {};
  Object.defineProperty(own, Symbol.hasInstance, { value: () => true });
  const reproto = function () {}; Object.setPrototypeOf(reproto, H);
  const cut = function () {}; Object.setPrototypeOf(cut, null);
  const swapped = function () {}; const before = new swapped(); swapped.prototype = {};
  const proxy = new Proxy(F, {}); let traps = 0;
  const trapped = new Proxy({}, { getPrototypeOf() { traps++; return F.prototype; } });
  const bad = function () {}; bad.prototype = 3;
  const nullProto = Object.create(null);
  return [
    is(new F(), F), is({}, F), is(new B(), A), is(new A(), B), is(1, F), is(null, F), is("s", String),
    is(7, H), is(new H(), H), is(7, HH), is(new F(), bound), is(new F(), boundTwice), is({}, bound),
    is({}, lazy), is(new lazy(), lazy), thrown(() => is({}, arrow)), is(1, arrow), is(5, own),
    is(7, reproto), is(new cut(), cut), is(before, swapped), is(new swapped(), swapped),
    is(new F(), proxy), is(trapped, F), traps, thrown(() => is({}, bad)), is(2, bad), is(nullProto, Object),
    thrown(() => is({}, {})), thrown(() => is({}, 1)), is([], Array), is([], Object), is(F, Function),
    is(bound, Function), is(Object.create(F.prototype), F),
  ].join();
}
const expected = "true,false,true,false,false,false,false,true,false,true,true,true,false,false,true," +
  "TypeError,false,true,true,true,false,true,true,true,1,TypeError,false,false,TypeError,TypeError," +
  "true,true,true,true,true";
for (let i = 0; i < 300; i++) check("instanceof", round(), expected);

// Built from either end, indexed while it grows, and with pairs across pieces.
let left = "", right = "", sum = 0;
for (let i = 0; i < 4000; i++) {
  left += String.fromCharCode(97 + (i % 26)); right = String.fromCharCode(97 + (i % 26)) + right;
  if (i % 97 === 0) sum += left.charCodeAt(i) + right.charCodeAt(0) + left.at(-1).length;
}
for (let i = 0; i < 4000; i++) sum += left.charCodeAt(i) - right.charCodeAt(3999 - i);
check("ropes", sum, 9240);
let pairs = "x".repeat(300);
for (let i = 0; i < 300; i++) pairs = pairs + "\ud83d" + "\ude00";
check("pairs", pairs.codePointAt(898), 0x1f600);
check("pairs in order", [...pairs].length, 600);
check("own property", Object.getOwnPropertyDescriptor(pairs, 301).value.charCodeAt(0), 0xde00);

// Halves add up to an integer every other time.
function halves(n) {
  let s = 0;
  for (let r = 0; r < 30; r++) { const a = []; for (let i = 0; i < n; i++) a.push(i * 0.5); s = 0; for (let i = 0; i < a.length; i++) s += a[i]; }
  return s;
}
for (let i = 0; i < 5; i++) check("halves", halves(1001), 250250);

if (failures !== 0) throw new Error(failures + " failures");
console.log("ok");
