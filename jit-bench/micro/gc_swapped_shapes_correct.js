// Two shapes of equal size trade addresses. The semispaces alternate, and the
// collector copies the shapes in the order of the registers holding a and b, so
// swapping the registers makes b's shape land where a's shape was two
// collections earlier. A body that keeps running through both would accept it
// with the guard patched for a's shape and read the wrong slot. Run with a 4MB
// heap: converting the BigInt allocates about 11KB per iteration, which gives
// several collections per native segment.
function wrongReads(a, b, big, n, period) {
  let bad = 0;
  for (let i = 0; i < n; i++) {
    const text = "a" + big;
    if (a.p !== 7 || text.length < 9) bad++;
    if (i % period === 0) { const t = a; a = b; b = t; }
  }
  return bad;
}
const big = BigInt("0x1" + "0".repeat(9000));
// Whether a swap lands between the right collections depends on the period.
let bad = 0;
for (const period of [5, 23, 97]) {
  bad += wrongReads({ p: 7, q: -1 }, { q: -1, p: 7 }, big, 1000, period);
}
if (bad) throw Error("gc_swapped_shapes_correct: " + bad + " wrong reads");
console.log("gc_swapped_shapes_correct OK");
