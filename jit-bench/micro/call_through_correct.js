// Calls that used to leave native code: getters, `call` and `apply`, rest parameters,
// tiny functions, and reads at sites with too many shapes.
function eq(a, b, what) { if (!Object.is(a, b)) throw Error(what + ": " + String(a) + " not " + String(b)); }
const R = 200;

// Getters: own, inherited, external, several at one site, replaced, removed, throwing.
function read(o) { return o.g; }
class A { constructor(x) { this.x = x; } get g() { let s = 0; for (let i = 0; i < 2; i++) s += this.x; return s; } }
class B extends A { get g() { return super.g + 1; } }
class C { get g() { "use strict"; return this; } }
const own = { x: 3, get g() { return this.x * 10; } };
const wide = {}; for (let i = 0; i < 20; i++) wide["w" + i] = i; Object.defineProperty(wide, "g", { get() { return this.w19; }, configurable: true });
const onlySetter = { set g(v) {} };
const thrower = { get g() { for (let i = 0; i < 2; i++); throw new RangeError("getter"); } };
function caught(f) { try { f(); } catch (e) { return e.constructor.name; } return "none"; }
for (let r = 0; r < R; r++) {
  eq(read(new A(r)), 2 * r, "inherited"); eq(read(new B(r)), 2 * r + 1, "super"); const c = new C(); eq(read(c), c, "receiver");
  eq(read(own), 30, "own"); eq(read(wide), 19, "external"); eq(read(onlySetter), undefined, "only setter"); eq(caught(() => read(thrower)), "RangeError", "throws"); eq(read({ g: r }), r, "data");
}
const swap = {}; let version = 0; const define = (n) => Object.defineProperty(swap, "g", { get() { for (let i = 0; i < 2; i++); return n; }, configurable: true });
function readSwap() { return swap.g; }
for (let n = 0; n < 6; n++) { define(n); for (let r = 0; r < R; r++) eq(readSwap(), n, "replaced"); }
delete swap.g; for (let r = 0; r < R; r++) eq(readSwap(), undefined, "removed");
const proto = { get g() { return 1; } }, child = Object.create(proto); function readChild() { return child.g; }
for (let r = 0; r < R; r++) eq(readChild(), 1, "before shadowing"); Object.defineProperty(child, "g", { value: 2 }); for (let r = 0; r < R; r++) eq(readChild(), 2, "after shadowing");
let depth = 0; const chain = { get g() { return depth-- > 0 ? this.g + 1 : 0; } };
for (let r = 0; r < 20; r++) { depth = 25; eq(read(chain), 25, "deep getters"); }
function last(o) { const before = [o.x]; return before[0] + o.g; }
for (let r = 0; r < R; r++) eq(last(new A(r)), 3 * r, "getter at the end");
function loop(o, n) { let s = 0.5; for (let i = 0; i < n; i++) s += o.g * 0.5; return s; }
for (let r = 0; r < 50; r++) eq(loop(new A(1), 40), 40.5, "getter in a loop");

// `call` and `apply`.
function sloppy(a, b, c) { let n = arguments.length; for (let i = 0; i < 2; i++) n += 0; return [this === globalThis ? "global" : typeof this, n, a, b, c].join(); }
function strict(a, b) { "use strict"; let n = arguments.length; for (let i = 0; i < 2; i++) n += 0; return [this === undefined ? "undefined" : this === null ? "null" : typeof this, n, a, b].join(); }
function viaCall(f, t, a, b) { return f.call(t, a, b); } function viaNone(f) { return f.call(); }
function viaApply(f, t, list) { return f.apply(t, list); } function twice(f, t, a) { return Function.prototype.call.call(f, t, a); } function mixed(f, t, a) { return f.call.apply(f, [t, a]); }
const holes = [1, , 3], many = Array.from({ length: 300 }, (_, i) => i), like = { length: 2, 0: "p", 1: "q" };
const bound = sloppy.bind(7, "bound"), proxy = new Proxy(strict, {});
for (let r = 0; r < R; r++) {
  eq(viaCall(sloppy, null, 1, 2), "global,2,1,2,", "sloppy null"); eq(viaCall(sloppy, 5, 1, 2), "object,2,1,2,", "sloppy number"); eq(viaCall(strict, 5, 1, 2), "number,2,1,2", "strict number"); eq(viaCall(strict, null, 1, 2), "null,2,1,2", "strict null");
  eq(viaNone(sloppy), "global,0,,,", "no arguments"); eq(viaNone(strict), "undefined,0,,", "no arguments");
  eq(viaApply(strict, {}, [1, 2]), "object,2,1,2", "apply"); eq(viaApply(strict, {}, []), "object,0,,", "empty"); eq(viaApply(strict, {}, null), "object,0,,", "null"); eq(viaApply(strict, {}, undefined), "object,0,,", "undefined");
  eq(viaApply(sloppy, {}, holes), "object,3,1,,3", "holes"); eq(viaApply(sloppy, {}, many), "object,300,0,1,2", "many"); eq(viaApply(sloppy, {}, like), "object,2,p,q,", "array-like"); eq(caught(() => viaApply(strict, {}, 5)), "TypeError", "not a list");
  eq(twice(strict, 1, 2), "number,1,2,", "call.call"); eq(mixed(strict, 1, 2), "number,1,2,", "call.apply"); eq(viaCall(bound, 1, 2, 3), "object,3,bound,2,3", "bound"); eq(viaCall(proxy, 1, 2, 3), "number,2,2,3", "proxy");
  eq(caught(() => viaCall.call(null, { call: Function.prototype.call }, 1)), "TypeError", "not a function");
  eq(viaCall(Math.max, null, r, 3), Math.max(r, 3), "builtin"); eq(viaApply(String.fromCharCode, null, [65, 66]), "AB", "builtin apply");
}
Array.prototype[1] = "hole"; for (let r = 0; r < R; r++) eq(viaApply(sloppy, {}, holes), "object,3,1,hole,3", "inherited hole"); delete Array.prototype[1];

// Rest parameters.
function rest(a, ...others) { others.push(a); return others; } function restLength(a, b, ...others) { return others.length; }
for (let r = 0; r < R; r++) { eq(rest(1, 2, 3).join(), "2,3,1", "rest"); eq(rest(1).join(), "1", "empty rest"); eq(rest().length, 1, "missing"); eq(restLength(...many), 298, "long rest"); eq(restLength(1), 0, "none"); eq(rest(0, 1.5, "s", {}).length, 4, "kinds"); }

// Tiny functions.
function empty() {} function one() { return 1; } function self() { return this; } function pass(x) { return x; } function make(x) { return { x }; } function Tiny(x) { this.x = x; } function forward(x) { return pass(x); }
function useTiny(r) { return (empty() === undefined) + one() + pass(r) + make(r).x + new Tiny(r).x + forward(r) + (self.call(own) === own); }
for (let r = 0; r < R; r++) eq(useTiny(r), 3 + 4 * r, "tiny");

// More shapes than a site can remember: inherited, missing, and changed later.
class Base { inherited() { return this.id; } } class Mid extends Base {}
function shape(k, x) { const o = k % 2 ? new Mid() : Object.create({ inherited: Base.prototype.inherited }); for (let i = 0; i < k; i++) o["s" + k + "_" + i] = i; o.id = x; if (k === 7) o.maybe = "own"; return o; }
const objects = Array.from({ length: 24 }, (_, k) => shape(k, k)); function probe(o) { return o.maybe; } function method(o) { return o.inherited(); }
for (let r = 0; r < R; r++) for (let k = 0; k < objects.length; k++) { eq(probe(objects[k]), k === 7 ? "own" : undefined, "missing"); eq(method(objects[k]), k, "method"); }
Base.prototype.maybe = "base"; for (let k = 0; k < objects.length; k++) eq(probe(objects[k]), k === 7 ? "own" : k % 2 ? "base" : undefined, "added");
Object.defineProperty(Base.prototype, "maybe", { get() { return "getter " + this.id; } }); for (let k = 0; k < objects.length; k++) eq(probe(objects[k]), k === 7 ? "own" : k % 2 ? "getter " + k : undefined, "accessor");
const trap = Object.create(new Proxy({}, { get: (_, key) => "trap " + String(key) })); for (let r = 0; r < R; r++) { eq(probe(trap), "trap maybe", "proxy"); eq(probe("string"), undefined, "string"); eq(probe(5), undefined, "number"); eq(probe([]), undefined, "array"); eq(probe(empty), undefined, "function"); eq(caught(() => probe(null)), "TypeError", "null"); }

// Text that was built piece by piece.
let text = ""; for (let i = 0; i < 400; i++) text += String.fromCharCode(97 + i % 26) + "x"; let wideText = text + "漢"; text.indexOf("zz"); wideText.indexOf("zz");
function unit(s, i) { return s.charCodeAt(i); } function char(s, i) { return s.charAt(i); }
for (let r = 0; r < 800; r++) { eq(unit(text, r), r % 2 ? 120 : 97 + (r / 2) % 26, "rope"); eq(unit(wideText, 800), 0x6f22, "wide rope"); eq(char(text, 1), "x", "charAt"); }
for (let r = 0; r < R; r++) { const fresh = text + r + text; eq(unit(fresh, 800), 48 + Number(String(r)[0]), "unflattened"); }
console.log("call_through_correct OK");
