// JIT benchmark kernels. Each returns a checksum; harness times repeated runs.
function intLoop(n) {
  let s = 0;
  for (let i = 0; i < n; i++) { s += i * 3 - (i >> 2); if (s > 1000000000) s -= 999999937; }
  return s;
}
function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
function callLoop(n) {
  function add(a, b) { return a + b; }
  let s = 0;
  for (let i = 0; i < n; i++) s = add(s, i & 7);
  return s;
}
function propRead(n) {
  const o = { x: 3, y: 5, z: 7 };
  let s = 0;
  for (let i = 0; i < n; i++) s += o.x * o.y + o.z;
  return s;
}
function propWrite(n) {
  const o = { x: 0, y: 0 };
  for (let i = 0; i < n; i++) { o.x = i; o.y = o.x + 1; }
  return o.y;
}
function methodCall(n) {
  const o = { v: 1, inc(d) { this.v += d; return this.v; } };
  let s = 0;
  for (let i = 0; i < n; i++) s += o.inc(1) & 15;
  return s + o.v;
}
function arraySum(n) {
  const a = [];
  for (let i = 0; i < 1000; i++) a.push(i);
  let s = 0;
  for (let r = 0; r < n; r++) for (let i = 0; i < a.length; i++) s += a[i];
  return s;
}
function arrayMap(n) {
  const a = [];
  for (let i = 0; i < 500; i++) a.push(i * 1.5);
  let s = 0;
  for (let r = 0; r < n; r++) { const b = a.map(x => x * 2 + 1); s += b[499]; }
  return s;
}
function doubleMath(n) {
  let x = 1.5, s = 0;
  for (let i = 0; i < n; i++) { x = x * 1.0000001 + 0.5; if (x > 1000) x -= 999; s += x; }
  return s;
}
function stringOps(n) {
  const str = "abcdefghijklmnopqrstuvwxyz0123456789";
  let s = 0;
  for (let i = 0; i < n; i++) { s += str.charCodeAt(i % 36); s += str.length; }
  return s;
}
function stringIndex(n) {
  const str = "abcdefghijklmnopqrstuvwxyz0123456789";
  let s = 0;
  for (let i = 0; i < n; i++) s += str[i % 36].charCodeAt(0);
  return s;
}
function closureLoop(n) {
  let c = 0;
  const inc = () => { c += 1; return c; };
  let s = 0;
  for (let i = 0; i < n; i++) s += inc() & 7;
  return s;
}
function polyRead(n) {
  const objs = [{x:1,y:2},{y:3,x:4},{x:5,z:6,y:7},{w:8,x:9}];
  let s = 0;
  for (let i = 0; i < n; i++) s += objs[i & 3].x;
  return s;
}
function protoRead(n) {
  function P() { this.a = 4; }
  P.prototype.b = 6;
  const o = new P();
  let s = 0;
  for (let i = 0; i < n; i++) s += o.a + o.b;
  return s;
}
function bitwise(n) {
  let x = 123456789;
  for (let i = 0; i < n; i++) { x ^= x << 13; x ^= x >>> 17; x ^= x << 5; }
  return x;
}
function nestedLoop(n) {
  let s = 0;
  for (let i = 0; i < n; i++) for (let j = 0; j < 100; j++) s += i * j & 31;
  return s;
}
function objectAlloc(n) {
  let s = 0;
  for (let i = 0; i < n; i++) { const o = { x: i, y: i + 1 }; s += o.x + o.y; }
  return s;
}
function compareLoop(n) {
  let s = 0;
  for (let i = 0; i < n; i++) {
    if (i % 3 === 0) s += 1; else if (i % 3 === 1) s += 2; else s -= 1;
    if (s === null) s = 0;
  }
  return s;
}

const cases = [
  ["intLoop", () => intLoop(3000000)],
  ["fib", () => fib(27)],
  ["callLoop", () => callLoop(2000000)],
  ["propRead", () => propRead(2000000)],
  ["propWrite", () => propWrite(2000000)],
  ["methodCall", () => methodCall(1000000)],
  ["arraySum", () => arraySum(3000)],
  ["arrayMap", () => arrayMap(2000)],
  ["doubleMath", () => doubleMath(3000000)],
  ["stringOps", () => stringOps(1000000)],
  ["stringIndex", () => stringIndex(1000000)],
  ["closureLoop", () => closureLoop(1000000)],
  ["polyRead", () => polyRead(2000000)],
  ["protoRead", () => protoRead(2000000)],
  ["bitwise", () => bitwise(3000000)],
  ["nestedLoop", () => nestedLoop(20000)],
  ["objectAlloc", () => objectAlloc(500000)],
  ["compareLoop", () => compareLoop(2000000)],
];

// Warmup once (also compiles JIT), then time REPS runs, report best.
const REPS = 3;
let total = 0;
for (const [name, fn] of cases) {
  let result = fn();
  let best = Infinity;
  for (let r = 0; r < REPS; r++) {
    const t0 = Date.now();
    result = fn();
    const dt = Date.now() - t0;
    if (dt < best) best = dt;
  }
  total += best;
  console.log(name + " " + best + " " + result);
}
console.log("TOTAL " + total);
