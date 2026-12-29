// A callback inlined into an array builtin has a loop that uses up the budget, so
// the poll inside it may collect. The builtin then goes on without the inlined
// callback, and its result array must have been updated.
function sumBelow(n) { let s = 0; for (let i = 0; i < n; i++) s += i & 3; return s; }
const input = Array.from({ length: 24 }, (_, i) => (i % 3 === 0 ? 2500 : i));
const expected = input.map(sumBelow).join();
const kept = input.filter((x) => sumBelow(x) % 2 === 0).join();
function mapped(a) {
  return a.map((x) => { let s = 0; for (let i = 0; i < x; i++) s += i & 3; return s; });
}
function filtered(a) {
  return a.filter((x) => { let s = 0; for (let i = 0; i < x; i++) s += i & 3; return s % 2 === 0; });
}
function reduced(a) {
  return a.reduce((o, x) => { let s = 0; for (let i = 0; i < x; i++) s += i & 3; return o; }, { tag: 7 });
}
for (let round = 0; round < 60; round++) {
  const m = mapped(input);
  if (m.join() !== expected) throw Error("map " + round);
  if (filtered(input).join() !== kept) throw Error("filter " + round);
  if (reduced(input).tag !== 7) throw Error("reduce " + round);
}
console.log("driver_refill_gc_correct OK");
