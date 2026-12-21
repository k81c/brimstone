/*---
description: >
  Map/Set single-probe entry API, per-map seeded hash, and last-entry
  probe cache preserve SameValueZero, iteration order, and mutation
  semantics, including full-table existing-key operations and resize.
---*/

// SameValueZero key identity.
const m = new Map();
m.set(NaN, "nan");
assert.sameValue(m.get(NaN), "nan");
m.set(-0, "zero");
assert.sameValue(m.get(0), "zero");
assert.sameValue(m.size, 2);
for (const key of m.keys()) {
  if (key === 0) assert.sameValue(Object.is(key, -0), false);
}
m.set(1, "one");
assert.sameValue(m.get(1.0), "one");
m.set(1n, "big");
assert.sameValue(m.get(1), "one");
assert.sameValue(m.get(1n), "big");
const sym = Symbol("s");
m.set(sym, "sym");
assert.sameValue(m.get(sym), "sym");
assert.sameValue(m.get(Symbol("s")), undefined);
const obj = {};
m.set(obj, "obj");
assert.sameValue(m.get(obj), "obj");
assert.sameValue(m.get({}), undefined);
m.set("ab" + "cd", "concat");
assert.sameValue(m.get("abcd"), "concat");
m.set("", "empty");
assert.sameValue(m.get(""), "empty");

// Iteration order: overwrite keeps position, delete + reinsert moves to end.
const ordered = new Map();
for (let i = 0; i < 20; i++) ordered.set("k" + i, i);
ordered.set("k5", 55);
assert.compareArray(
  [...ordered.keys()],
  Array.from({ length: 20 }, (_, i) => "k" + i)
);
ordered.delete("k5");
ordered.set("k5", 5);
assert.sameValue([...ordered.keys()][19], "k5");
ordered.clear();
assert.sameValue(ordered.size, 0);
ordered.set("a", 1);
assert.compareArray([...ordered.keys()], ["a"]);

// Full table: existing-key set/add/getOrInsert must not lose entries, and
// inserting a new key grows without disturbing order or values.
const full = new Map();
for (let i = 0; i < 64; i++) full.set(i, i * 10);
full.set(63, 999);
assert.sameValue(full.get(63), 999);
assert.sameValue(full.size, 64);
assert.sameValue(full.getOrInsert(63, 1), 999);
assert.sameValue(full.getOrInsert(64, 640), 640);
assert.sameValue(full.size, 65);
for (let i = 0; i < 64; i++) {
  assert.sameValue(full.get(i), i === 63 ? 999 : i * 10);
}
const fullSet = new Set();
for (let i = 0; i < 64; i++) fullSet.add(i);
fullSet.add(63);
assert.sameValue(fullSet.size, 64);
fullSet.add(64);
assert.sameValue(fullSet.size, 65);

// Repeated same-key and alternating-key operations (probe cache shapes),
// including delete/clear invalidation.
const cache = new Map();
cache.set("a", 1);
assert.sameValue(cache.get("a"), 1);
cache.delete("a");
assert.sameValue(cache.get("a"), undefined);
cache.set("a", 2);
assert.sameValue(cache.get("a"), 2);
cache.clear();
assert.sameValue(cache.get("a"), undefined);
cache.set("b", 30);
assert.sameValue(cache.get("a"), undefined);
assert.sameValue(cache.get("b"), 30);
for (let i = 0; i < 200; i++) {
  cache.set("x", i);
  assert.sameValue(cache.get("x"), i);
}
for (let i = 0; i < 200; i++) {
  cache.set("p", i);
  cache.set("q", i * 2);
  assert.sameValue(cache.get("p"), i);
  assert.sameValue(cache.get("q"), i * 2);
}

// getOrInsert / getOrInsertComputed semantics.
const goi = new Map();
assert.sameValue(goi.getOrInsert("a", 1), 1);
assert.sameValue(goi.getOrInsert("a", 2), 1);
assert.sameValue(
  goi.getOrInsertComputed("b", (k) => {
    assert.sameValue(k, "b");
    return 7;
  }),
  7
);
assert.sameValue(goi.getOrInsertComputed("b", () => 9), 7);
assert.sameValue(
  goi.getOrInsertComputed("c", () => {
    goi.set("c", 100);
    return 5;
  }),
  5
);
assert.sameValue(goi.get("c"), 5);
assert.throws(Error, () => {
  goi.getOrInsertComputed("d", () => {
    throw new Error("x");
  });
});
assert.sameValue(goi.has("d"), false);

// Mutation during iteration, including growth and clear.
const mut = new Map();
for (let i = 0; i < 10; i++) mut.set(i, i);
const seen = [];
for (const [k] of mut) {
  seen.push(k);
  if (k === 0) {
    mut.set(100, 100);
    mut.delete(1);
    mut.set(2, 222);
  }
}
assert.compareArray(seen, [0, 2, 3, 4, 5, 6, 7, 8, 9, 100]);
assert.sameValue(mut.get(2), 222);

const grow = new Map();
for (let i = 0; i < 100; i++) grow.set(i, i);
let count = 0;
grow.forEach((v, k) => {
  count++;
  if (k === 0) {
    for (let i = 100; i < 300; i++) grow.set(i, i);
  }
});
assert.sameValue(count, 300);

// Adversarial-ish key distributions stay correct at scale.
const strided = new Map();
for (let i = 0; i < 2000; i++) strided.set(i * 8192, i);
for (let i = 0; i < 2000; i++) assert.sameValue(strided.get(i * 8192), i);
const prefixed = new Map();
for (let i = 0; i < 2000; i++) {
  prefixed.set("aaaaaaaaaaaaaaaaaaaaaaaa" + i, i);
}
for (let i = 0; i < 2000; i++) {
  assert.sameValue(prefixed.get("aaaaaaaaaaaaaaaaaaaaaaaa" + i), i);
}
