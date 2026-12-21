// Delayed canonicalization correctness: -0, NaN, integral doubles
// escaping to property/Map key/array index/string/Object.is.
function check(cond, msg) { if (!cond) throw Error(msg); }

// Loop-carried double becoming integral, then escaping.
function integralEscape(n) {
  let x = 0.5, s = 0;
  for (let i = 0; i < n; i++) { x = x + 0.5; s += x; }
  return [x, s];
}
let r = integralEscape(100000);
check(r[0] === 50000.5, "x " + r[0]);
check(Number.isInteger(r[1]), "s integer");

// -0 produced in double loop, sign must survive escape.
function negZero(n) {
  let x = -0.5;
  for (let i = 0; i < n; i++) { x = x * 2 + 1; if (x > 0) x = -0.5; }
  let y = x + 0.5; // 0? x=-0.5 -> 0 (+0)
  let z = -1.5;
  for (let i = 0; i < n; i++) z = z * 0.5 - 0.75 + 0.75; // -> -0 eventually? z halves toward 0 from below
  return [y, z, 1 / (x * 0), Object.is(x * 0, -0)];
}
r = negZero(100000);
check(Object.is(r[0], 0) && !Object.is(r[0], -0), "y +0 " + r[0]);
check(r[2] === -Infinity, "1/-0 " + r[2]);
check(r[3] === true, "Object.is -0");

// NaN propagation through double loop and escape.
function nanLoop(n) {
  let x = 1.5;
  for (let i = 0; i < n; i++) { x = x * 1.0000001 + 0.5; if (i === n - 2) x = x - x; }
  return x;
}
// x-x = 0 not NaN; use 0/0 style via Infinity-Infinity
function nanLoop2(n) {
  let x = 1.5, s = 0;
  for (let i = 0; i < n; i++) { x = x * 2 + 0.5; s += x; if (x > 1e308) x = 1.5; }
  let inf = 1 / 0;
  let nan = inf - inf;
  let y = nan + 1.5;
  for (let i = 0; i < 1000; i++) y = y * 2 + 1;
  return [s > 0, y, Number.isNaN(y), y === y];
}
r = nanLoop2(100000);
check(r[0] && Number.isNaN(r[1]) && r[2] && !r[3], "nan " + r);

// Integral double as Map key / Set / property / array index / string.
function escapeKeys(n) {
  let x = 0.5;
  for (let i = 0; i < n; i++) x = x + 0.5;
  // x = 0.5 + n/2 ; choose n even -> integral .5? n=99999 -> 50000
  const m = new Map();
  m.set(x, "hit");
  const o = {};
  o[x] = 7;
  const a = [];
  a[x % 100] = 9;
  return [x, m.get(50000), m.has(x), o["50000"], a[0], String(x), `${x}`, x + ""];
}
r = escapeKeys(99999);
check(r[0] === 50000, "key x " + r[0]);
check(r[1] === "hit" && r[2] === true, "map key " + r);
check(r[3] === 7 && r[4] === 9, "prop/index " + r);
check(r[5] === "50000" && r[6] === "50000" && r[7] === "50000", "string " + r);

// Set with integral double then lookup by SMI literal.
function setEscape(n) {
  let x = 1.5;
  for (let i = 0; i < n; i++) x = x + 0.5;
  const s = new Set();
  s.add(x);
  return [x, s.has(50002), s.has(x), s.size];
}
r = setEscape(100001); // 1.5 + 50000.5 = 50002
check(r[0] === 50002 && r[1] && r[2] && r[3] === 1, "set " + r);

// Double loop with escape inside (property store each iter).
function storeInLoop(n) {
  const o = { v: 0 };
  let x = 0.5;
  for (let i = 0; i < n; i++) { x = x + 0.5; o.v = x; }
  return o.v;
}
check(storeInLoop(100000) === 50000.5, "storeInLoop");

// Double loop calling a function each iter (escape via call).
function callInLoop(n) {
  let x = 0.5, s = 0;
  const f = (v) => v + 1;
  for (let i = 0; i < n; i++) { x = x + 0.5; s += f(x); }
  return s;
}
check(callInLoop(1000) === 251750, "callInLoop " + callInLoop(1000));

// Non-number entering double loop guard: string accumulator.
function stringAcc(n) {
  let x = "a";
  for (let i = 0; i < n; i++) x = x + "b";
  return x.length;
}
check(stringAcc(1000) === 1001, "stringAcc");

// Mixed: double then string via += in loop.
function mixed(n) {
  let x = 1.5;
  for (let i = 0; i < n; i++) { x = x * 1.0001 + 0.5; if (x > 1000) x -= 999; }
  return x;
}
let a = mixed(100000);
check(a > 0 && a < 2000, "mixed " + a);

// Relational with NaN in loop.
function nanCompare(n) {
  let x = 0 / 0, c = 0;
  for (let i = 0; i < n; i++) { x = x + 1.5; if (x > 0) c++; if (x < 0) c += 10; if (x >= 0) c += 100; }
  return c;
}
check(nanCompare(100000) === 0, "nanCompare");

// Division loop, integral results.
function divLoop(n) {
  let x = 100000.5;
  for (let i = 0; i < n; i++) x = x / 2 + 0.25;
  return x;
}
check(Math.abs(divLoop(100000) - 0.5) < 1e-9, "divLoop " + divLoop(100000));

// Inc/Dec on double.
function incDouble(n) {
  let x = 0.5;
  for (let i = 0; i < n; i++) { x++; x--; x += 0.5; }
  return x;
}
check(incDouble(100000) === 50000.5, "incDouble " + incDouble(100000));

console.log("all ok");
