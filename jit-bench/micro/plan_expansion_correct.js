// Round C4 inline-plan expansion correctness: polymorphic
// plans, scope-store fusion, CallArg return continuation,
// callee-internal loops, mutual recursion plans.
function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
function eq(a, e, name) { check(name + " got " + a + " want " + e, Object.is(a, e)); }

// Polymorphic plans: 4 callees, 5th megamorphic, arg-prop
// and this-prop shapes.
function pa(x) { return x * 2 + 1; }
function pb(x) { return x * 3 - 1; }
function pc(x) { return x + 7; }
function pd(x) { return x * x % 97; }
const fs = [pa, pb, pc, pd];
let out = 0;
for (let i = 0; i < 20000; i++) out += fs[i & 3](i % 100);
let want = 0;
for (let i = 0; i < 20000; i++)
  want += [x => x * 2 + 1, x => x * 3 - 1, x => x + 7, x => x * x % 97][i & 3](i % 100);
eq(out, want, "poly4");
function pe(x) { return x - 3; }
out = 0;
for (let i = 0; i < 20000; i++) out += (i % 5 === 4 ? pe : fs[i & 3])(i % 100);
check("poly5 finite", Number.isFinite(out));
function pv(o) { return o.v * 2; }
function pw(o) { return o.w + 1; }
out = 0;
for (let i = 0; i < 20000; i++) out += (i & 1 ? pw : pv)({ v: 3, w: 4 });
eq(out, 20000 * 5.5, "poly argprop same shape");
const o1 = { x: 1, m() { return this.x + 1; } };
const o2 = { x: 2, m() { return this.x * 10; } };
out = 0;
for (let i = 0; i < 20000; i++) { const o = i & 1 ? o2 : o1; out += o.m(); }
eq(out, 10000 * 2 + 10000 * 20, "poly this");

// Scope-store fusion (accumulator callbacks).
const arr = [];
for (let i = 0; i < 100; i++) arr.push(i);
for (let k = 0; k < 200; k++) {
  let acc = 0;
  arr.forEach(x => { acc += x * 2; });
  eq(acc, 9900, "forEachAcc");
}
for (let k = 0; k < 200; k++) {
  let acc = 0;
  const r = arr.map(x => { acc += x; return x + 1; });
  eq(acc, 4950, "mapAcc");
  eq(r[99], 100, "mapAcc r");
}
for (let k = 0; k < 200; k++) {
  let acc = 0;
  const r = arr.filter(x => { acc += x; return x % 2 === 0; });
  eq(acc, 4950, "filterAcc");
  eq(r.length, 50, "filter len");
}
const arr2 = [1, 2, 3, "x", 5];
let acc2 = 0;
arr2.forEach(x => { acc2 += x; });
eq(acc2, "6x5", "forEach string acc");
const sentinel = new Error("boom");
let caught = null;
let acc3 = 0;
try {
  arr.forEach(x => { acc3 += x; if (x === 50) throw sentinel; });
} catch (e) { caught = e; }
check("fusion throw identity", caught === sentinel);

// CallArg return continuation.
function step(v, cb) { cb(v + 1); }
let v = 0;
for (let k = 0; k < 5000; k++) {
  v = k;
  for (let i = 0; i < 100; i++) step(v, (x) => { v = x * 2 - 1; });
}
check("callback finite", Number.isFinite(v));
let got = 0;
for (let k = 0; k < 10000; k++) step(k, (x) => { got = x; });
eq(got, 10000, "callarg last");
function step2(v, cb) { const r = cb(v + 1); return r + 1; }
let ret = 0;
for (let k = 0; k < 10000; k++) ret = step2(k, (x) => x * 2);
eq(ret, 20001, "callarg return value");
let got2 = 0;
for (let k = 0; k < 10000; k++)
  step(k, k & 1 ? (x) => { got2 = x + 100; } : (x) => { got2 = x; });
eq(got2, 10100, "callarg poly cb");
let typeThrew = false;
try { step(1, 42); } catch (e) { typeThrew = e instanceof TypeError; }
check("callarg TypeError", typeThrew);
caught = null;
try {
  for (let k = 0; k < 10000; k++)
    step(k, (x) => { if (x === 5000) throw sentinel; });
} catch (e) { caught = e; }
check("callarg throw identity", caught === sentinel);

// Callee-internal loops.
function sumTo(n) { let s = 0; for (let i = 0; i < n; i++) s += i * 3 - 1; return s; }
out = 0;
for (let k = 0; k < 20000; k++) out += sumTo(50);
eq(out, 20000 * sumTo(50), "loop callee");
eq(sumTo(0), 0, "loop zero");
eq(sumTo(-5), 0, "loop negative");
check("loop double", Number.isFinite(sumTo(10.5)));
function countDown(n) { let s = 0; while (n > 0) { s += n % 7; n--; } return s; }
out = 0;
for (let k = 0; k < 20000; k++) out += countDown(50);
eq(out, 20000 * countDown(50), "loop while");
for (let k = 0; k < 200; k++) {
  const r = arr.map(x => { let s = 0; for (let i = 0; i < x % 20; i++) s += i; return s; });
  eq(r[19], 171, "fusion loop");
}

// Mutual recursion plans.
function isEven(n) { return n === 0 ? true : isOdd(n - 1); }
function isOdd(n) { return n === 0 ? false : isEven(n - 1); }
for (let k = 0; k < 2000; k++) {
  eq(isEven(1000), true, "mutual even");
  eq(isOdd(999), true, "mutual odd");
}
const origOdd = isOdd;
isOdd = function (n) { return true; };
eq(isEven(3), true, "mutual reassign");
isOdd = origOdd;
eq(isEven(3), false, "mutual restored");
function makeMutual() {
  const ev = n => n === 0 ? true : od(n - 1);
  const od = n => n === 0 ? false : ev(n - 1);
  return ev;
}
const ev = makeMutual();
for (let k = 0; k < 2000; k++) eq(ev(500), true, "scope mutual");
let threw = false;
try { isEven(10000000); } catch (e) { threw = e instanceof RangeError; }
check("mutual deep RangeError", threw);

// Proven-number arithmetic after a scope store, then a type
// change on the same site.
function accFn() { let a = 0; return (x) => { a += x; return x + 1; }; }
const af = accFn();
out = 0;
for (let k = 0; k < 10000; k++) out += af(1);
eq(out, 20000, "proven arith");
eq(af("s"), "s1", "proven arith string after");

// Written arguments are shadowed: a miss re-executes with
// pristine argv, and fusion driver arg slots stay intact.
function decLoop(n) { let s = 0; while (n > 0) { s += n; n--; } return s; }
out = 0;
for (let k = 0; k < 20000; k++) out += decLoop(100);
eq(out, 20000 * 5050, "arg-write loop");
function missingArg(x, y) { y = 5; return x + y; }
out = 0;
for (let k = 0; k < 20000; k++) out += missingArg(1);
eq(out, 20000 * 6, "missing arg write");
for (let k = 0; k < 200; k++) {
  const r = arr.filter(x => { x = x + 1; return x % 2 === 0; });
  eq(r[0], 1, "fusion param write keeps element");
  eq(r.length, 50, "fusion param write len");
}

console.log("plan_expansion_correct OK");
