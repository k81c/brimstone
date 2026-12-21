// Hot kernels + allocation churn forcing frequent moving GCs.
// Run with a small heap to make collections frequent, e.g.
//   bs --jit --min-heap-size 8MB --max-heap-size 8MB gc_churn.js
// Shapes/props/globals exercise IC + shadow guards; churn objects
// die young. Before GC-surviving identity every collection cleared
// the code cache + admission, so most entries were re-warmup.
let g = 3;
function kernel(a, o) {
  let s = 0;
  for (let i = 0; i < a.length; i++) {
    s += a[i] * g + o.x - o.y;
    if (s > 100000000) s %= 1000003;
  }
  return s;
}
function churn(n) {
  let t = 0;
  for (let i = 0; i < n; i++) {
    const o = { a: i, b: i + 1, c: "s" + (i % 97) };
    const arr = [o.a, o.b, i, i * 2];
    t += arr[2] + o.b;
    if (t > 100000000) t %= 999983;
  }
  return t;
}
const data = [];
for (let i = 0; i < 512; i++) data.push(i % 13);
const obj = { x: 5, y: 2 };
let total = 0;
for (let round = 0; round < 300; round++) {
  total += kernel(data, obj);
  total += churn(4000);
  total %= 1000000007;
}
console.log(total);
