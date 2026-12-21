// Plan-heavy callers (inline plans + map fusion + sort comparator
// stub) with allocation churn: plan-bearing bodies are evicted on
// GC but plans/admission survive, so recompilation expands the
// repaired plan immediately instead of re-recording 8 calls and
// re-warming 64.
function inc(o) { o.x += 1; o.y += o.x; return o.y; }
function runInc(n) {
  const o = { x: 0, y: 0 };
  let s = 0;
  for (let i = 0; i < n; i++) s += inc(o) % 89;
  return s;
}
function runMap(n) {
  const a = [];
  for (let i = 0; i < 200; i++) a.push(i);
  let s = 0;
  for (let r = 0; r < n; r++) {
    const b = a.map((v) => v * 2 + 1);
    s += b[199] % 89;
  }
  return s;
}
function runSort(n) {
  let s = 0;
  for (let r = 0; r < n; r++) {
    const a = [];
    for (let i = 0; i < 120; i++) a.push((i * 37 + r) % 101);
    a.sort((x, y) => x - y);
    s += a[119];
  }
  return s;
}
function churn(n) {
  let t = 0;
  for (let i = 0; i < n; i++) {
    const o = { a: i, b: "s" + (i % 89) };
    t += o.a;
    if (t > 100000000) t %= 999983;
  }
  return t;
}
let total = 0;
for (let round = 0; round < 40; round++) {
  total += runInc(4000) % 100000;
  total += runMap(60);
  total += runSort(30);
  total += churn(6000) % 1000;
  total %= 1000000007;
}
console.log(total);
