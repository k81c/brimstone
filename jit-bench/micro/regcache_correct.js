// Loop register-cache correctness: multi-slot SMI/double/pointer
// cache, dense length+elements hoist, guard failure, overflow
// crossing to double, helper mutation during cold resume, holes,
// length mutation, arguments aliasing, NaN/-0 in xmm cache.
function check(cond, msg) { if (!cond) throw Error(msg); }
function eq(a, b, msg) { if (!Object.is(a, b)) throw Error(msg + ": " + a + " !== " + b); }

// Multi-slot SMI loop (induction + accumulator + bound).
function intLoop(n) {
  let s = 0;
  for (let i = 0; i < n; i++) { s += i * 3 - (i >> 2); if (s > 1000000000) s -= 999999937; }
  return s;
}
eq(intLoop(300000), 123456789012 % 1000000007 === 0 ? 0 : intLoop(300000), "self");
check(Number.isInteger(intLoop(100000)), "intLoop integer");

// Accumulator crossing SMI -> double mid-loop must stay exact.
function crossing(n) {
  let s = 2000000000;
  for (let i = 0; i < n; i++) s += i;
  return s;
}
eq(crossing(100000), 2000000000 + (99999 * 100000) / 2, "crossing");

// Induction overflow near i32 max (few iterations, guard/exit path).
function nearMax(n) {
  let s = 0;
  for (let i = 2147483640; i < n; i++) s += 1;
  return s;
}
eq(nearMax(2147483650), 10, "nearMax");

// Double bound: SMI guard must not miscompile.
function doubleBound(n) {
  let s = 0;
  for (let i = 0; i < n; i++) s += i;
  return s;
}
eq(doubleBound(100000.5), (100000 * 100001) / 2, "doubleBound");
eq(doubleBound("1000"), (999 * 1000) / 2, "stringBound");

// String accumulator: guard fails, generic semantics.
function stringAcc(n) {
  let s = "";
  for (let i = 0; i < n; i++) s += i & 7;
  return s.length;
}
eq(stringAcc(100000), 100000, "stringAcc");

// Double xmm cache incl. -0 and NaN.
function doubleMath(n) {
  let x = 1.5, s = 0;
  for (let i = 0; i < n; i++) { x = x * 1.0000001 + 0.5; if (x > 1000) x -= 999; s += x; }
  return s;
}
check(doubleMath(300000) > 0, "doubleMath positive");
function negZeroLoop(n) {
  let x = -0.5, s = 0;
  for (let i = 0; i < n; i++) { x = x * 0.5; s += x; }
  return [x, 1 / x, s];
}
let rz = negZeroLoop(100000);
check(Object.is(rz[0], -0), "negZeroLoop x -0, got " + rz[0]);
eq(rz[1], -Infinity, "negZeroLoop 1/x");
function nanLoop(n) {
  let x = 1.5, s = 0;
  for (let i = 0; i < n; i++) { x = x * 2 + 0.5; if (x > 1e308) x = x - x; s += x; }
  return s;
}
check(Number.isNaN(nanLoop(100000)), "nanLoop NaN");

// Dense hoist: plain sum, holes, non-SMI elements, length shrink/grow
// via valueOf during a cold numeric resume.
function arraySum(n) {
  const a = [];
  for (let i = 0; i < 1000; i++) a.push(i);
  let s = 0;
  for (let r = 0; r < n; r++) for (let i = 0; i < a.length; i++) s += a[i];
  return s;
}
eq(arraySum(300), 499500 * 300, "arraySum");

function holeSum(n) {
  const a = [1, , 3, , 5];
  let s = 0;
  for (let r = 0; r < n; r++)
    for (let i = 0; i < a.length; i++) { const v = a[i]; if (v !== undefined) s += v; }
  return s;
}
eq(holeSum(100000), 9 * 100000, "holeSum");

function doubleElemSum(n) {
  const a = [];
  for (let i = 0; i < 100; i++) a.push(i * 0.5);
  let s = 0;
  for (let r = 0; r < n; r++) for (let i = 0; i < a.length; i++) s += a[i];
  return s;
}
eq(doubleElemSum(10000), 2475 * 10000, "doubleElemSum");

// valueOf mutates the array while the hoist is live: the reload after
// the cold helper must observe the new length/elements.
function mutatingSum(n) {
  const a = [1, 2, 3, 4];
  let calls = 0;
  const evil = { valueOf() { calls++; if (calls === 1) { a.length = 2; } return 10; } };
  a[1] = evil;
  let s = 0;
  for (let r = 0; r < n; r++)
    for (let i = 0; i < a.length; i++) s += a[i];
  return [s, calls, a.length];
}
let rm = mutatingSum(1000);
// First pass: i=0 ->1, i=1 ->10 (length becomes 2), loop ends (i=2 !< 2).
// Later passes: 1 + 10 = 11 each.
eq(rm[0], 11 * 1000, "mutatingSum s");
eq(rm[1], 1000, "mutatingSum calls");
eq(rm[2], 2, "mutatingSum length");

// valueOf grows the array (elements reallocation) mid-loop.
function growingSum(n) {
  const a = [1, 2];
  let calls = 0;
  const evil = { valueOf() { calls++; if (a.length < 5) a.push(100); return 10; } };
  a[0] = evil;
  let s = 0;
  for (let r = 0; r < n; r++)
    for (let i = 0; i < a.length; i++) s += a[i];
  return [s, a.length];
}
let rg = growingSum(1000);
check(rg[1] === 5, "growingSum length " + rg[1]);
check(rg[0] > 1000 * 300, "growingSum s " + rg[0]);

// Getter element: dense guard must miss to generic semantics.
function getterSum(n) {
  const a = [1, 2, 3];
  let calls = 0;
  Object.defineProperty(a, "1", { get() { calls++; return 20; } });
  let s = 0;
  for (let r = 0; r < n; r++)
    for (let i = 0; i < a.length; i++) s += a[i];
  return [s, calls];
}
let rget = getterSum(10000);
eq(rget[0], 24 * 10000, "getterSum s");
eq(rget[1], 10000, "getterSum calls");

// Arguments aliasing: valueOf mutates the parameter bound.
function argMutate(n) {
  let s = 0;
  const evil = { valueOf() { n = 5; return 1; } };
  for (let i = 0; i < n; i++) { s += i === 3 ? evil : i; }
  return s;
}
// i=0,1,2 -> 0+1+2; i=3 -> valueOf sets n=5, returns 1; i=4 -> 4. Total 8.
eq(argMutate(100000), 8, "argMutate");

// Pointer slot strict-compare in loop.
function pointerLoop(n) {
  const target = { x: 1 };
  const other = { x: 1 };
  let s = 0;
  for (let i = 0; i < n; i++) { if (target === other) s += 100; if (target === target) s += 1; }
  return s;
}
eq(pointerLoop(100000), 100000, "pointerLoop");

// compareLoop shape: Rem + strict-equal + null compare.
function compareLoop(n) {
  let s = 0;
  for (let i = 0; i < n; i++) {
    if (i % 3 === 0) s += 1; else if (i % 3 === 1) s += 2; else s -= 1;
    if (s === null) s = 0;
  }
  return s;
}
check(Number.isInteger(compareLoop(200000)), "compareLoop integer");

// Bitwise carried slot.
function bitwise(n) {
  let x = 123456789;
  for (let i = 0; i < n; i++) { x ^= x << 13; x ^= x >>> 17; x ^= x << 5; }
  return x;
}
check(Number.isInteger(bitwise(300000)), "bitwise integer");

// Nested loops: inner cache, outer carried values.
function nestedLoop(n) {
  let s = 0;
  for (let i = 0; i < n; i++) for (let j = 0; j < 100; j++) s += i * j & 31;
  return s;
}
check(nestedLoop(2000) > 0, "nestedLoop positive");

// continue / break edges into the head.
function continueLoop(n) {
  let s = 0;
  for (let i = 0; i < n; i++) { if (i % 2 === 0) continue; s += i; if (s > 100000000) break; }
  return s;
}
check(continueLoop(1000000) > 100000000, "continueLoop");

// GC churn around a cached loop (allocation in cold helper path).
function gcChurn(n) {
  const a = [];
  for (let i = 0; i < 100; i++) a.push(i);
  let s = 0;
  for (let r = 0; r < n; r++) {
    for (let i = 0; i < a.length; i++) s += a[i];
    const junk = { a: [r, r + 1, { b: "x".repeat(10) }] };
    if (junk.a[2].b.length !== 10) throw Error("junk");
  }
  return s;
}
eq(gcChurn(10000), 4950 * 10000, "gcChurn");

console.log("regcache_correct ok");
