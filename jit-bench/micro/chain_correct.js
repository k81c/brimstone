"use strict";
// Chain-call correctness: generated-code frame push + chained return,
// builtin callback entry. Run under --jit, --jit-gc-stress,
// --jit-direct-gc-stress and a small heap; every check must print ok.
let failures = 0;
function check(name, actual, expected) {
  const ok = Object.is(actual, expected);
  if (!ok) { failures++; console.log("FAIL", name, actual, "!=", expected); }
  else console.log("ok", name);
}

// Non-inlinable callee (loop body) called hot from a loop: chain path.
function work(x) { let s = 0; for (let i = 0; i < 10; i++) s += x + i; return s; }
let total = 0;
for (let i = 0; i < 5000; i++) total += work(i % 7);
check("chain basic", total, (() => { let t = 0; for (let i = 0; i < 5000; i++) { let s = 0; for (let j = 0; j < 10; j++) s += (i % 7) + j; t += s; } return t; })());

// Mutual recursion through short Linkable wrappers.
function isEven(n) { return n === 0 ? true : isOdd(n - 1); }
function isOdd(n) { return n === 0 ? false : isEven(n - 1); }
let evens = 0;
for (let i = 0; i < 2000; i++) if (isEven(100)) evens++;
check("mutual", evens, 2000);

// Under/over-application, arguments object, rest.
function argsFn(a, b) {
  let s = arguments.length * 100 + (a | 0) + (b | 0);
  for (let i = 0; i < 5; i++) s += i;
  return s;
}
let at = 0;
for (let i = 0; i < 3000; i++) at += argsFn(i % 3) + argsFn(1, 2, 3, 4);
check("arguments", at, (() => { let t = 0; for (let i = 0; i < 3000; i++) t += (100 + (i % 3) + 10) + (400 + 3 + 10); return t; })());
function restFn(a, ...rest) { let s = a; for (let i = 0; i < rest.length; i++) s += rest[i]; for (let i = 0; i < 5; i++) s += 0; return s; }
let rt = 0;
for (let i = 0; i < 3000; i++) rt += restFn(1, 2, 3);
check("rest", rt, 18000);

// this: strict, sloppy object/nullish/primitive (boxing misses to helper).
function strictThis() { let s = 0; for (let i = 0; i < 5; i++) s += i; return this === undefined ? s : -1; }
let st = 0;
for (let i = 0; i < 3000; i++) st += strictThis();
check("strict this", st, 30000);
const sloppyThis = new Function("let s=0; for (let i=0;i<5;i++) s+=i; return [typeof this, this instanceof Number ? this.valueOf() : (this === globalThis ? 'global' : 'other'), s].join(':');");
let sl = "";
for (let i = 0; i < 3000; i++) sl = sloppyThis.call(42);
check("sloppy boxed this", sl, "object:42:10");
for (let i = 0; i < 3000; i++) sl = sloppyThis.call(null);
check("sloppy nullish this", sl, "object:global:10");
const holder = { v: 7, method(x) { let s = this.v + x; for (let i = 0; i < 5; i++) s += i; return s; } };
let mt = 0;
for (let i = 0; i < 3000; i++) mt += holder.method(1);
check("method this", mt, 3000 * 18);

// Exception through chained frames: handler in caller, finally in callee.
let finallyCount = 0;
function thrower(x) {
  try {
    let s = 0; for (let i = 0; i < 5; i++) s += x;
    if (x % 100 === 0) throw new Error("boom" + x);
    return s;
  } finally { finallyCount++; }
}
let caught = 0, sum = 0;
for (let i = 0; i < 3000; i++) {
  try { sum += thrower(i); } catch (e) { caught++; if (!/^boom\d+$/.test(e.message)) failures++; }
}
check("exception caught", caught, 30);
check("finally count", finallyCount, 3000);

// Stack overflow: RangeError, caught, engine still usable.
function recurse(n) { return recurse(n + 1) + 1; }
let overflow = "";
try { recurse(0); } catch (e) { overflow = e.constructor.name; }
check("stack overflow", overflow, "RangeError");
check("after overflow", work(3), 75);

// Polymorphic call site: alternating callees.
function polyA(x) { let s = 0; for (let i = 0; i < 6; i++) s += x; return s; }
function polyB(x) { let s = 0; for (let i = 0; i < 6; i++) s += x * 2; return s; }
const polys = [polyA, polyB];
let pt = 0;
for (let i = 0; i < 6000; i++) pt += polys[i & 1](3);
check("polymorphic", pt, 3000 * 18 + 3000 * 36);

// Closure identity change at a site (same function, new scope).
function makeAdder(k) { return function (x) { let s = x + k; for (let i = 0; i < 5; i++) s += 1; return s; }; }
let add = makeAdder(10);
let ct = 0;
for (let i = 0; i < 3000; i++) { if (i === 1500) add = makeAdder(100); ct += add(1); }
check("closure identity", ct, 1500 * 16 + 1500 * 106);

// Generator/async/class/bound/proxy callees miss to the helper.
function* gen(x) { yield x + 1; yield x + 2; }
let gt = 0;
for (let i = 0; i < 1000; i++) { const g = gen(i); gt += g.next().value; }
check("generator callee", gt, (() => { let t = 0; for (let i = 0; i < 1000; i++) t += i + 1; return t; })());
class Klass { constructor(x) { this.x = x; } }
let classErr = "";
for (let i = 0; i < 1000; i++) { try { Klass(1); } catch (e) { classErr = e.constructor.name; } }
check("class ctor call error", classErr, "TypeError");
const bound = work.bind(null, 5);
let bt = 0;
for (let i = 0; i < 3000; i++) bt += bound();
check("bound callee", bt, 3000 * 95);
const proxied = new Proxy(work, { apply(t, thisArg, args) { return t(args[0]) + 1; } });
let prt = 0;
for (let i = 0; i < 1000; i++) prt += proxied(2);
check("proxy callee", prt, 1000 * 66);

// Return-value canonicalization through chained return.
function negZero() { let s = 0; for (let i = 0; i < 5; i++) s += i; return -0; }
function nanFn() { let s = 0; for (let i = 0; i < 5; i++) s += i; return NaN; }
let nz = 1, nn = 0;
for (let i = 0; i < 3000; i++) { nz = negZero(); nn = nanFn(); }
check("neg zero", 1 / nz, -Infinity);
check("nan", Number.isNaN(nn), true);

// Getter + Promise-then callback entry (medium straight-line bodies).
const gobj = { _v: 3, get v() { let s = this._v; for (let i = 0; i < 30; i++) s += i * 2 - (s & 3); return s % 997; } };
let gv = 0;
for (let i = 0; i < 5000; i++) gv += gobj.v;
check("getter", gv > 0, true);

let p = Promise.resolve(0);
for (let i = 0; i < 5000; i++) {
  p = p.then((v) => { let s = v; for (let j = 0; j < 30; j++) s += j * 3 - (s & 7); return s % 100000; });
}
p.then((v) => {
  check("promise then", typeof v, "number");
  console.log(failures === 0 ? "ALL OK" : "FAILURES " + failures);
  if (failures !== 0) throw new Error("chain_correct failures");
});
