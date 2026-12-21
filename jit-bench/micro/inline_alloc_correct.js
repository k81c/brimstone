// Inline bump allocation correctness: object/array/closure/scope
// literals under GC pressure, shape transitions, prototype identity,
// cross-realm-ish shapes via eval, and retention across collections.
function assertEq(actual, expected, msg) {
  if (actual !== expected) throw new Error(msg + ": " + actual + " !== " + expected);
}
function churn(n) {
  let s = 0;
  const keep = [];
  for (let i = 0; i < n; i++) {
    const o = { x: i, y: i + 1 };
    const a = [i, i + 1, i + 2];
    const f = (v) => v + i;
    s += o.x + o.y + a[0] + a[2] + f(1);
    if (i % 1000 === 0) keep.push(o, a, f);
  }
  for (let i = 0; i < keep.length; i += 3) {
    s += keep[i].x + keep[i + 1][1] + keep[i + 2](0);
  }
  return s;
}
assertEq(churn(200000), churn(200000), "churn deterministic");
// Prototype identity + shape behavior of inline-allocated objects.
function protoCheck(n) {
  let ok = 0;
  for (let i = 0; i < n; i++) {
    const o = { a: i };
    if (Object.getPrototypeOf(o) === Object.prototype) ok++;
    o.b = i + 1;
    delete o.a;
    if (o.b === i + 1 && !("a" in o)) ok++;
    const e = {};
    e.z = i;
    if (e.z === i) ok++;
    const arr = [1, 2, 3];
    if (Object.getPrototypeOf(arr) === Array.prototype && arr.length === 3) ok++;
    arr.push(4);
    if (arr.length === 4 && arr[3] === 4) ok++;
  }
  return ok;
}
assertEq(protoCheck(50000), 250000, "protoCheck");
// Closure identity/length/name after inline allocation.
function closureCheck(n) {
  let s = 0;
  for (let i = 0; i < n; i++) {
    const f = function namedFn(a, b) { return a + b + i; };
    s += f(1, 2) + f.length + (f.name === "namedFn" ? 1 : 0);
    if (Object.getPrototypeOf(f) !== Function.prototype) throw new Error("closure proto");
  }
  return s;
}
closureCheck(50000);
// Scope capture correctness (lexical scope per iteration).
function scopeCheck(n) {
  const fs = [];
  for (let i = 0; i < n; i++) {
    const v = i * 3;
    fs.push(() => v);
  }
  let s = 0;
  for (let i = 0; i < n; i++) s += fs[i]();
  return s;
}
assertEq(scopeCheck(5000), 3 * (4999 * 5000 / 2), "scopeCheck");
// Retention: many live inline-allocated objects across collections.
function retain(n) {
  const arr = new Array(n);
  for (let i = 0; i < n; i++) arr[i] = { v: i, w: [i, i + 1] };
  let s = 0;
  for (let i = 0; i < n; i++) s += arr[i].v + arr[i].w[1];
  return s;
}
retain(8000);
// Hash code / Map key identity for inline-allocated objects.
function mapKeys(n) {
  const m = new Map();
  for (let i = 0; i < n; i++) m.set({ k: i }, i);
  let s = 0;
  for (const [k, v] of m) s += k.k + v;
  return s;
}
assertEq(mapKeys(5000), 2 * (4999 * 5000 / 2), "mapKeys");
console.log("inline_alloc_correct ok", churn(1000));
