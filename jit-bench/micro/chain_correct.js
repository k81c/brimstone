// Calls between compiled functions. Bodies are padded so that they are not inlined.
function check(actual, expected, name) {
  if (!Object.is(actual, expected)) throw new Error(name + ": " + String(actual) + " != " + String(expected));
}
function pad(x) { let s = x | 0; for (let i = 0; i < 3; i++) s = (s * 3 + i) | 0; s = (s ^ 5) | 0; return s; }
const WARM = 400;

// Arguments: missing, extra, many, and the arguments object.
function arity(a, b, c) { pad(1); return (a === undefined ? "u" : a) + "," + (b === undefined ? "u" : b) + "," + (c === undefined ? "u" : c); }
function counted() { pad(2); let s = arguments.length; for (let i = 0; i < arguments.length; i++) s += arguments[i]; return s; }
function rest(a, ...others) { pad(3); return a + others.length * 10 + (others[1] | 0); }
function mapped(a, b) { pad(4); arguments[0] = 9; if (arguments.length > 1) { b = 7; return a + arguments[1]; } return a; }
function defaults(a, b = a + 1) { pad(5); return a * b; }
function callArguments(i) {
  check(arity(), "u,u,u", "none"); check(arity(1), "1,u,u", "one"); check(arity(1, 2, 3, 4, 5), "1,2,3", "extra");
  check(counted(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12), 90, "many"); check(rest(1, 2, 3), 24, "rest");
  check(mapped(1, 2), 16, "mapped"); check(mapped(1), 9, "mapped missing"); check(defaults(3), 12, "default"); check(defaults(i, 2), i * 2, "default given");
}
for (let i = 0; i < WARM; i++) callArguments(i);

// Receivers.
function sloppyThis() { pad(6); return this; }
function strictThis() { "use strict"; pad(7); return this; }
const holder = { sloppyThis, strictThis };
Number.prototype.sloppyThis = sloppyThis; Number.prototype.strictThis = strictThis;
function receivers(i) {
  check(sloppyThis(), globalThis, "sloppy"); check(strictThis(), undefined, "strict");
  check(holder.sloppyThis(), holder, "object"); check(holder.strictThis(), holder, "strict object");
  check(typeof (5).sloppyThis(), "object", "boxed"); check((5).strictThis(), 5, "strict primitive");
  check(sloppyThis.call(null), globalThis, "null"); check(strictThis.call(null), null, "strict null");
}
for (let i = 0; i < WARM; i++) receivers(i);

// Exceptions leave through any number of compiled callers.
function thrower(n) { pad(n); if (n % 7 === 0) throw new RangeError("t" + n); return n; }
function through(n) { const r = thrower(n); pad(r); return r + 1; }
function catching(n) { let log = 0; try { log = through(n); } catch (e) { log = -e.message.length; } finally { log += 1000; } return log; }
function returningFinally(n) { try { return through(n); } catch (e) { return "c"; } finally { pad(1); } }
for (let i = 0; i < WARM; i++) {
  check(catching(i), i % 7 === 0 ? 1000 - ("t" + i).length : i + 1001, "catch");
  check(returningFinally(i), i % 7 === 0 ? "c" : i + 1, "finally");
}
function names() { pad(1); return new Error("x").stack; }
function outerNames() { const s = names(); pad(1); return s; }
let trace; for (let i = 0; i < WARM; i++) trace = outerNames();
check(/names[^]*outerNames/.test(trace), true, "stack trace");

// Recursion past the native depth limit, and stack overflow.
function depth(n) { pad(n); if (n === 0) return 0; return 1 + depth(n - 1); }
for (let i = 0; i < 100; i++) check(depth(20), 20, "shallow");
check(depth(5000), 5000, "deep");
let reached = 0;
function forever() { reached++; pad(1); return forever() + 1; }
for (let i = 0; i < 3; i++) {
  reached = 0; let caught;
  try { forever(); } catch (e) { caught = e; }
  check(caught instanceof RangeError, true, "overflow"); check(reached > 5000, true, "overflow depth");
}
function even(n) { pad(n); return n === 0 ? true : odd(n - 1); }
function odd(n) { pad(n); return n === 0 ? false : even(n - 1); }
for (let i = 0; i < WARM; i++) check(even(i), i % 2 === 0, "mutual");

// One site, many callees of every kind, some of which cannot be entered.
class Base { constructor(v) { this.v = v; pad(1); } method(x) { pad(x); return this.v + x; } get g() { pad(1); return this.v; } }
class Derived extends Base { method(x) { pad(x); return super.method(x) * 2; } }
const kinds = [
  function a(x) { pad(x); return x + 1; }, (x) => { pad(x); return x + 2; }, new Base(3).method.bind(new Base(3)),
  function* gen(x) { pad(x); yield x; }, async function f(x) { pad(x); return x; }, Math.abs, new Proxy(function p(x) { pad(x); return x + 7; }, {}),
  Base, 42, { valueOf() { return 1; } },
];
function invoke(f, x) { return f(x); }
const outcomes = [];
for (let i = 0; i < WARM * 5; i++) {
  const f = kinds[i % kinds.length]; let r;
  try { r = invoke(f, i); if (typeof r === "object") r = Object.prototype.toString.call(r); } catch (e) { r = e.constructor.name; }
  if (i >= WARM * 5 - kinds.length) outcomes.push(r - i || r);
}
check(outcomes.join(), "1,2,3,[object Generator],[object Promise],1995,7,TypeError,TypeError,TypeError", "kinds");
const objects = [new Base(1), new Derived(2), { method(x) { pad(x); return "o" + x; } }];
function dispatch(o, x) { return o.method(x); }
for (let i = 0; i < WARM; i++) {
  check(dispatch(objects[0], i), i + 1, "base"); check(dispatch(objects[1], i), (i + 2) * 2, "derived"); check(dispatch(objects[2], i), "o" + i, "literal");
}

// The callee replaces itself, its caller's binding, or its caller's locals.
let target = function first(x) { pad(x); return x; };
function viaBinding(x) { return target(x); }
for (let i = 0; i < WARM; i++) check(viaBinding(i), i, "first");
target = function second(x) { pad(x); return -x - 1; };
for (let i = 0; i < WARM; i++) check(viaBinding(i), -i - 1, "second");
function closures() { let n = 0; const add = (x) => { pad(x); n += x; return n; }; let r = 0; for (let i = 0; i < 20; i++) r = add(i); return r + n; }
for (let i = 0; i < WARM; i++) check(closures(), 380, "captured");
function swap(a, b) { pad(a); return a > 0 ? swap(b - 1, a) : b; }
for (let i = 0; i < WARM; i++) check(swap(5, 5), swap(5, 5), "same slots");
function doubles(x) { let s = x * 0.5; for (let i = 0; i < 4; i++) s = s * 1.5 + 0.25; return s; }
function useDoubles(n) { let s = 0; for (let i = 0; i < n; i++) s += doubles(i) - doubles(-i); return s; }
for (let i = 0; i < 50; i++) check(useDoubles(20), 961.875, "doubles");
check(Object.is((function () { return (function (x) { pad(1); return -x; })(0); })(), -0), true, "-0");

// Collections while many compiled callers are active.
function churn(n) { let last = null; for (let i = 0; i < n; i++) last = { i, prev: [i, i + 1], s: "k" + i }; return last; }
function nest(n, keep) { const mine = { n, keep }; if (n === 0) { churn(60000); return mine; } const below = nest(n - 1, mine); pad(n); check(mine.n, n, "live"); return below.keep ? below : mine; }
for (let i = 0; i < 30; i++) { const r = nest(50, null); check(r.n, 0, "gc result"); let k = r, c = 0; while (k) { c++; k = k.keep; } check(c, 51, "gc chain"); }

// A native in between, as in recursive descent through Function.prototype.call.
function parse(n) { pad(n); if (n <= 0) return 1; return wrap(parse, n - 1) + 1; }
function wrap(f, n) { const r = f.call(null, n); pad(r); return r; }
for (let i = 0; i < 500; i++) check(parse(8), 9, "call");
const sorted = () => [5, 3, 9, 1].sort((a, b) => { pad(a); return thrower(1) * (a - b); }).join();
for (let i = 0; i < WARM; i++) check(sorted(), "1,3,5,9", "sort");
const getter = new Base(4); function readGetter(o) { return o.g; }
for (let i = 0; i < WARM; i++) check(readGetter(getter), 4, "getter");

// Long runs of compiled calls below many natives share one native stack.
function run(n, left) { pad(n); if (n > reached) reached = n; return (left > 0 ? run(n + 1, left - 1) : run.call(null, n + 1, 300)) + 1; }
for (let i = 0; i < 3; i++) {
  reached = 0; let caught;
  try { run(0, 300); } catch (e) { caught = e; }
  check(caught instanceof RangeError, true, "nested overflow"); check(reached > 3000, true, "nested depth");
}

// Assigning through every caller while a plan matures in the middle of a loop.
function small(x) { return x + 1; }
function longLoop(n, f) { let s = 0; for (let i = 0; i < n; i++) { s = f(s); if (i % 1000 === 0) pad(i); } return s; }
check(longLoop(20000, small), 20000, "plan"); check(longLoop(20000, (x) => { pad(x); return x + 2; }), 40000, "other plan");
console.log("ok");
