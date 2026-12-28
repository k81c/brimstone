// Native code calls through Function.prototype.call and apply, and getters.
function check(actual, expected, name) {
  if (!Object.is(actual, expected)) throw new Error(name + ": " + String(actual) + " != " + String(expected));
}
function pad(x) { let s = x | 0; for (let i = 0; i < 3; i++) s = (s * 3 + i) | 0; return s; }
function show(...values) { return values.map((v) => (v === undefined ? "u" : v === null ? "n" : typeof v === "object" ? "o" : String(v))).join(); }
const N = 600;

// Bodies are padded so that they are not inlined.
function strictSum(a, b, c) { "use strict"; pad(1); return show(this, a, b, c, arguments.length); }
function sloppy(a, b) { pad(2); return this === globalThis ? "g" + show(a, b) : typeof this + show(a, b); }
function viaCall(f, t, i) {
  check(f.call(), show(undefined, undefined, undefined, undefined, 0), "call()");
  check(f.call(t), show(t, undefined, undefined, undefined, 0), "call(t)");
  check(f.call(t, i), show(t, i, undefined, undefined, 1), "call 1");
  check(f.call(t, i, 2, 3), show(t, i, 2, 3, 3), "call 3");
  check(f.call(t, i, 2, 3, 4, 5), show(t, i, 2, 3, 5), "call extra");
}
function viaApply(f, t, i, array) {
  check(f.apply(), show(undefined, undefined, undefined, undefined, 0), "apply()");
  check(f.apply(t), show(t, undefined, undefined, undefined, 0), "apply(t)");
  check(f.apply(t, null), show(t, undefined, undefined, undefined, 0), "apply null");
  check(f.apply(t, undefined), show(t, undefined, undefined, undefined, 0), "apply undefined");
  check(f.apply(t, array), show(t, array[0], array[1], array[2], array.length), "apply array");
  check(f.apply(t, [i, 2], 9), show(t, i, 2, undefined, 2), "apply ignores more");
}
const ARRAYS = [[], [1], [1, 2, 3], [1, 2, 3, 4], [1, , 3], new Array(5), Array.from({ length: 300 }, (_, i) => i), { length: 2, 0: 7, 1: 8 }, new Uint8Array([4, 5]),
  new Proxy([1, 2], {}), Object.assign([], { 5: 1 }), "zero".split("")];
for (let i = 0; i < N; i++) { viaCall(strictSum, [null, undefined, 1, "s", {}][i % 5], i); viaApply(strictSum, [null, undefined, 1, "s", {}][i % 5], i, ARRAYS[i % ARRAYS.length]); }
Array.prototype[1] = "hole";
for (let i = 0; i < N; i++) check(strictSum.apply(null, [1, , 3]), "n,1,hole,3,3", "hole on the prototype");
delete Array.prototype[1];
function badApply(x) { try { return sloppy.apply(null, x); } catch (e) { return e.constructor.name; } }
for (let i = 0; i < N; i++) { check(badApply(i % 2 ? 5 : "ab"), "TypeError", "bad list"); check(badApply([i]), "g" + i + ",u", "good list"); }
function receivers(i) {
  check(sloppy.call(null, i), "g" + i + ",u", "null"); check(sloppy.call(undefined), "gu,u", "undefined"); check(sloppy.call(5, i), "object" + i + ",u", "boxed");
  check(sloppy.apply("s", [i]), "object" + i + ",u", "boxed string"); check(sloppy.call({}, i, i), "object" + i + "," + i, "object");
}
for (let i = 0; i < N; i++) receivers(i);

// call and apply of each other, bound functions, constructors, natives, things that are not functions.
const call = Function.prototype.call, apply = Function.prototype.apply;
class Klass { constructor() { pad(1); } }
function* generator(x) { pad(x); yield x; }
const CALLEES = [strictSum, strictSum.bind("b", 0), Math.max, Klass, generator, new Proxy(strictSum, {}), async function (x) { pad(x); return x; }];
function anyCall(f, i) { try { const r = f.call(null, i, 2); return typeof r === "object" ? Object.prototype.toString.call(r) : String(r); } catch (e) { return e.constructor.name; } }
for (let i = 0; i < 4000; i++) {
  const k = i % 7;
  check(anyCall(CALLEES[k], i), ["n," + i + ",2,u,2", "b,0," + i + ",2,3", String(Math.max(i, 2)), "TypeError", "[object Generator]", "n," + i + ",2,u,2", "[object Promise]"][k], "callee " + k);
}
function layered(i) {
  check(call.call(strictSum, 1, i), "1," + i + ",u,u,1", "call.call"); check(call.apply(strictSum, [1, i]), "1," + i + ",u,u,1", "call.apply");
  check(apply.call(strictSum, 1, [i, 2]), "1," + i + ",2,u,2", "apply.call"); check(apply.apply(strictSum, [1, [i]]), "1," + i + ",u,u,1", "apply.apply");
  check(call.call(call, strictSum, 1, i), "1," + i + ",u,u,1", "call.call.call");
}
for (let i = 0; i < N; i++) layered(i);
const own = Object.assign(function () { return "f"; }, { call(x) { pad(x); return "own" + x; } });
function shadowed(f, x) { return f.call(x); }
for (let i = 0; i < N; i++) { check(shadowed(own, i), "own" + i, "own call"); check(shadowed(strictSum, i), i + ",u,u,u,0", "inherited call"); }
let notCallable = 0; for (let i = 0; i < N; i++) { try { call.call(i % 2 ? {} : 1, 2); } catch (e) { if (e instanceof TypeError) notCallable++; } } check(notCallable, N, "not callable");

// The array and the caller's arguments change during the call.
function mutate(list, x) { pad(x); list.length = 0; list.push(x); return x + arguments.length; }
for (let i = 0; i < N; i++) { const list = [null, i, 3]; list[0] = list; check(mutate.apply(null, list), i + 3, "mutated"); check(list.length, 1, "after"); }
function wrap(target) { return function (...rest) { pad(1); return target.apply(this, rest); }; }
const wrapped = wrap(wrap(strictSum)); for (let i = 0; i < N; i++) check(wrapped.call(3, i, 5), "o," + i + ",5,u,2", "wrappers");

// Exceptions, recursion and collections.
function thrower(x) { pad(x); if (x % 5 === 0) throw new RangeError("r" + x); return x; }
function caught(x) { let r; try { r = thrower.call(null, x); } catch (e) { r = e.message; } try { r += thrower.apply(null, [x]); } catch (e) { r += e.message; } return r; }
for (let i = 0; i < N; i++) check(caught(i), i % 5 ? 2 * i : "r" + i + "r" + i, "caught");
function down(n) { pad(n); return n === 0 ? 0 : 1 + (n & 1 ? down.call(null, n - 1) : down.apply(null, [n - 1])); }
for (let i = 0; i < 200; i++) check(down(8), 8, "recursion"); check(down(24), 24, "deep recursion");
function endless() { pad(1); return endless.call(null) + 1; }
for (let i = 0; i < 3; i++) { let e; try { endless(); } catch (x) { e = x; } check(e instanceof RangeError, true, "overflow"); }
function churn(n, o) { let last; for (let i = 0; i < n; i++) last = { i, a: [i] }; return o.v + last.a[0]; }
for (let i = 0; i < 30; i++) { const o = { v: i }; check(churn.call(null, 20000, o) + churn.apply(null, [20000, o]) + o.v, 3 * i + 39998, "collection"); }

// Getters.
class Box {
  constructor(v) { this.v = v; this.stack = [1, 2, v]; }
  get value() { pad(1); return this.v; }
  get last() { return at(this.stack, -1); }
  get strict() { "use strict"; pad(1); return arguments.length; }
  get bad() { pad(1); throw new RangeError("get" + this.v); }
  get big() { let s; for (let i = 0; i < 3000; i++) s = { i, box: this }; return s.box.v; }
  get deep() { pad(1); return this.v === 0 ? 0 : new Box(this.v - 1).deep + 1; }
}
class Sub extends Box { get value() { pad(1); return super.value * 2; } }
function at(list, i) { pad(i); return list[i < 0 ? list.length + i : i]; }
const literal = { v: 6, get value() { pad(1); return this.v * 3; } };
const many = []; for (let i = 0; i < 9; i++) many.push(Object.defineProperty({ ["k" + i]: 1 }, "value", { get() { pad(i); return -i; }, configurable: true }));
function readValue(o) { return o.value; }
function overwritten(o) { o = o.value; return o; }
const boxes = [new Box(1), new Sub(2), literal, { value: 9 }, Object.create(new Box(5)), new Proxy(new Box(7), {})];
for (let i = 0; i < N * 6; i++) check(readValue(boxes[i % 6]), [1, 4, 18, 9, 5, 7][i % 6], "getter " + (i % 6));
for (let i = 0; i < N * 9; i++) check(readValue(many[i % 9]), -(i % 9), "many getters");
for (let i = 0; i < N; i++) {
  const b = new Box(i); check(b.last, i, "last"); check(b.strict, 0, "no arguments"); check(overwritten(b), i, "same register");
  let m = ""; try { b.bad; } catch (e) { m = e.message; } check(m, "get" + i, "throwing getter");
  if (i % 20 === 0) check(b.big, i, "collecting getter"); if (i % 50 === 0) check(new Box(20).deep, 20, "recursive getter");
}
const setterOnly = { set value(x) {} }; for (let i = 0; i < N; i++) check(readValue(setterOnly), undefined, "setter only");
Object.defineProperty(Number.prototype, "self", { get() { "use strict"; pad(1); return this; }, configurable: true });
Object.defineProperty(String.prototype, "boxedType", { get() { pad(1); return typeof this; }, configurable: true });
for (let i = 0; i < N; i++) { check((i).self, i, "primitive getter"); check("s".boxedType, "object", "sloppy primitive getter"); }
const changing = new Box(3); for (let i = 0; i < N; i++) check(readValue(changing), 3, "before");
Object.defineProperty(Box.prototype, "value", { get() { pad(1); return "new"; }, configurable: true });
for (let i = 0; i < N; i++) check(readValue(changing), "new", "redefined"); Object.defineProperty(changing, "value", { value: "own" });
for (let i = 0; i < N; i++) check(readValue(changing), "own", "own value");
console.log("ok");
