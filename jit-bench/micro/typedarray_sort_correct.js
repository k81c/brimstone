// TypedArray sort/toSorted raw-slice correctness vs a reference sort.
function refSort(arr) {
  // Reference: comparator implementing CompareTypedArrayElements default.
  return Array.from(arr).sort((x, y) => {
    if (typeof x === "bigint") return x < y ? -1 : x > y ? 1 : 0;
    const xn = Number.isNaN(x), yn = Number.isNaN(y);
    if (xn && yn) return 0;
    if (xn) return 1;
    if (yn) return -1;
    if (x < y) return -1;
    if (x > y) return 1;
    if (x === 0 && y === 0) {
      const xs = 1 / x < 0, ys = 1 / y < 0;
      if (xs && !ys) return -1;
      if (!xs && ys) return 1;
    }
    return 0;
  });
}
function check(name, make, values) {
  const a = make(values);
  const want = refSort(a);
  const sorted = a.toSorted();
  // toSorted must not mutate source
  const srcAfter = Array.from(a);
  const orig = Array.from(make(values));
  for (let i = 0; i < orig.length; i++)
    if (!Object.is(srcAfter[i], orig[i]) && !(Number.isNaN(srcAfter[i]) && Number.isNaN(orig[i])))
      throw new Error(name + " toSorted mutated source at " + i);
  a.sort();
  for (const [label, got] of [["sort", a], ["toSorted", sorted]]) {
    if (got.length !== want.length) throw new Error(name + " " + label + " length");
    for (let i = 0; i < want.length; i++) {
      const g = got[i], w = want[i];
      const same = Object.is(g, w) || (typeof g === "number" && Number.isNaN(g) && Number.isNaN(w));
      if (!same) throw new Error(name + " " + label + "[" + i + "] got " + g + " want " + w);
    }
  }
}
let seed = 987654321;
function rnd() { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return seed; }
function randVals(n, f) { const v = []; for (let i = 0; i < n; i++) v.push(f()); return v; }

const ctors = [
  ["Int8", v => new Int8Array(v), () => (rnd() & 255) - 128],
  ["Uint8", v => new Uint8Array(v), () => rnd() & 255],
  ["Uint8Clamped", v => new Uint8ClampedArray(v), () => rnd() & 255],
  ["Int16", v => new Int16Array(v), () => (rnd() & 65535) - 32768],
  ["Uint16", v => new Uint16Array(v), () => rnd() & 65535],
  ["Int32", v => new Int32Array(v), () => rnd() - 1073741824],
  ["Uint32", v => new Uint32Array(v), () => rnd() * 2],
  ["Float32", v => new Float32Array(v), () => (rnd() / 2147483648 - 0.5) * 1e6],
  ["Float64", v => new Float64Array(v), () => (rnd() / 2147483648 - 0.5) * 1e12],
  ["BigInt64", v => new BigInt64Array(v.map(BigInt)), () => rnd() - 1073741824],
  ["BigUint64", v => new BigUint64Array(v.map(x => BigInt(x >>> 0))), () => rnd()],
];
for (const [name, make, gen] of ctors) {
  for (const n of [0, 1, 2, 3, 17, 127, 128, 129, 1000, 5000]) {
    check(name + "/" + n, make, randVals(n, gen));
  }
  // Already sorted / reverse sorted / all equal
  const sortedVals = randVals(300, gen).sort((x, y) => x - y);
  check(name + "/sorted", make, sortedVals);
  check(name + "/reversed", make, sortedVals.slice().reverse());
  check(name + "/equal", make, new Array(300).fill(sortedVals[0]));
}
if (typeof Float16Array !== "undefined") {
  for (const n of [2, 129, 1000]) {
    check("Float16/" + n, v => new Float16Array(v),
      randVals(n, () => (rnd() / 2147483648 - 0.5) * 100));
  }
}
// Float specials: NaN last, -0 before +0, infinities.
check("Float64Special", v => new Float64Array(v),
  [NaN, 1, -0, Infinity, -Infinity, 0, -1, NaN, 1e308, -1e308, 5e-324, -5e-324]);
check("Float32Special", v => new Float32Array(v),
  [NaN, 1, -0, Infinity, -Infinity, 0, -1, NaN]);
// NaN payloads preserved and stable: write distinct NaN bit patterns via DataView.
{
  const buf = new ArrayBuffer(8 * 6);
  const dv = new DataView(buf);
  const f = new Float64Array(buf);
  const payloads = [0x7ff8000000000001n, 0xfff8000000000002n, 0x7ff0000000000001n];
  dv.setBigUint64(0, payloads[0], true); f[1] = 1; dv.setBigUint64(16, payloads[1], true);
  f[3] = -1; dv.setBigUint64(32, payloads[2], true); f[5] = Infinity;
  f.sort();
  if (f[0] !== -1 || f[1] !== 1 || f[2] !== Infinity) throw new Error("nanPayload order " + Array.from(f));
  for (let i = 0; i < 3; i++) {
    const bits = dv.getBigUint64(8 * (3 + i), true);
    if (bits !== payloads[i]) throw new Error("nanPayload[" + i + "] " + bits.toString(16));
  }
}
// Subarray with byte offset (unaligned for wider kinds).
{
  const buf = new ArrayBuffer(64);
  const sub = new Int32Array(buf, 4, 8);
  sub.set([5, -3, 9, 0, -100, 42, 7, 7]);
  sub.sort();
  if (Array.from(sub).join(",") !== "-100,-3,0,5,7,7,9,42") throw new Error("subarray " + sub);
  const subF = new Float64Array(buf, 8, 4);
  subF.set([2.5, NaN, -0, 0]);
  const ts = subF.toSorted();
  if (!(ts[0] === 0 && 1 / ts[0] < 0 && ts[1] === 0 && 1 / ts[1] > 0 && ts[2] === 2.5 && Number.isNaN(ts[3])))
    throw new Error("subarrayF " + Array.from(ts));
}
// Comparator path unchanged (including NaN comparator result = equal, stability).
{
  const a = new Int32Array([3, 1, 2]);
  a.sort((x, y) => y - x);
  if (Array.from(a).join(",") !== "3,2,1") throw new Error("comparator");
  const b = new Float64Array([2, NaN, 1]);
  b.sort(() => NaN);
  if (!(b[0] === 2 && Number.isNaN(b[1]) && b[2] === 1)) throw new Error("comparatorNaN");
  let threw = false;
  try { new Int32Array([1]).sort(42); } catch (e) { threw = e instanceof TypeError; }
  if (!threw) throw new Error("comparatorType");
}
// Resizable buffer: bail path must still sort correctly; length-tracking too.
{
  const rab = new ArrayBuffer(16, { maxByteLength: 64 });
  const a = new Int32Array(rab, 0, 4);
  a.set([4, 3, 2, 1]);
  a.sort();
  if (Array.from(a).join(",") !== "1,2,3,4") throw new Error("resizable " + a);
  const tracking = new Int32Array(rab);
  tracking.set([9, 8, 7, 6]);
  const ts = tracking.toSorted();
  if (Array.from(ts).join(",") !== "6,7,8,9") throw new Error("tracking " + ts);
  rab.resize(8);
  const c = new Int32Array(rab);
  c.set([2, 1]);
  c.sort();
  if (Array.from(c).join(",") !== "1,2") throw new Error("resized " + c);
}
// Detached: sort throws TypeError (out of bounds), as before.
{
  const buf = new ArrayBuffer(16);
  const a = new Int32Array(buf);
  if (typeof ArrayBuffer.prototype.transfer === "function") {
    buf.transfer();
    let threw = false;
    try { a.sort(); } catch (e) { threw = e instanceof TypeError; }
    if (!threw) throw new Error("detached sort should throw");
  }
}
// Large counting-sort path (Uint16 >= 16384) and radix paths.
check("Uint16Large", v => new Uint16Array(v), randVals(50000, () => rnd() & 65535));
check("Int16Large", v => new Int16Array(v), randVals(50000, () => (rnd() & 65535) - 32768));
check("Float64Large", v => new Float64Array(v), randVals(20000, () => (rnd() / 2147483648 - 0.5) * 1e9));
console.log("typedarray_sort_correct ok");
