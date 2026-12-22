// TypedArray sort/toSorted micros (default comparator).
function timeit(name, fn, reps) {
  fn();
  let best = 1e18, out;
  for (let r = 0; r < reps; r++) {
    const t0 = Date.now();
    out = fn();
    const dt = Date.now() - t0;
    if (dt < best) best = dt;
  }
  console.log(name, best, out);
}
let seed = 123456789;
function rnd() { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return seed; }

function benchSort(name, make, n, iters) {
  const src = make(n);
  timeit(name, () => {
    let s = 0;
    for (let i = 0; i < iters; i++) {
      const a = src.slice();
      a.sort();
      s += Number(a[0]) + Number(a[n >> 1]) + Number(a[n - 1]);
    }
    return s;
  }, 5);
}
benchSort("taSortU8_1k", n => { const a = new Uint8Array(n); for (let i=0;i<n;i++) a[i]=rnd()&255; return a; }, 1000, 2000);
benchSort("taSortI32_1k", n => { const a = new Int32Array(n); for (let i=0;i<n;i++) a[i]=rnd()-1073741824; return a; }, 1000, 2000);
benchSort("taSortF64_1k", n => { const a = new Float64Array(n); for (let i=0;i<n;i++) a[i]=(rnd()/2147483648-0.5)*1e6; return a; }, 1000, 2000);
benchSort("taSortF64_100", n => { const a = new Float64Array(n); for (let i=0;i<n;i++) a[i]=(rnd()/2147483648-0.5)*1e6; return a; }, 100, 20000);
benchSort("taSortI32_100k", n => { const a = new Int32Array(n); for (let i=0;i<n;i++) a[i]=rnd(); return a; }, 100000, 50);
benchSort("taSortU8_100k", n => { const a = new Uint8Array(n); for (let i=0;i<n;i++) a[i]=rnd()&255; return a; }, 100000, 50);
benchSort("taSortBig64_1k", n => { const a = new BigInt64Array(n); for (let i=0;i<n;i++) a[i]=BigInt(rnd()-1073741824); return a; }, 1000, 1000);

const srcF = new Float64Array(1000);
for (let i=0;i<1000;i++) srcF[i]=(rnd()/2147483648-0.5)*1e6;
timeit("taToSortedF64_1k", () => {
  let s = 0;
  for (let i = 0; i < 2000; i++) { const a = srcF.toSorted(); s += a[0] + a[999]; }
  return s;
}, 5);
const srcI = new Int32Array(100);
for (let i=0;i<100;i++) srcI[i]=rnd();
timeit("taSortCmpI32_100", () => {
  let s = 0;
  for (let i = 0; i < 5000; i++) { const a = srcI.slice(); a.sort((x,y)=>x-y); s += a[0]+a[99]; }
  return s;
}, 5);
