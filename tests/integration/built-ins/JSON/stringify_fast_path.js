/*---
description: JSON.stringify fast path preserves generic serializer semantics.
---*/

// Plain data graphs serialize directly.
assert.sameValue(
  JSON.stringify({ id: 1, name: "item1", price: 1.75, tags: ["a", "b1"], active: true }),
  '{"id":1,"name":"item1","price":1.75,"tags":["a","b1"],"active":true}'
);
assert.sameValue(JSON.stringify([1, "x", null, false]), '[1,"x",null,false]');

// undefined/function/symbol are omitted from objects and become null in arrays.
assert.sameValue(JSON.stringify({ a: undefined, b: () => 1, c: Symbol(), d: 1 }), '{"d":1}');
assert.sameValue(JSON.stringify([undefined, () => 1, Symbol()]), "[null,null,null]");
assert.sameValue(JSON.stringify(undefined), undefined);
assert.sameValue(JSON.stringify({ f() {}, a: 1 }), '{"a":1}');

// Own key order: integer indices ascending, then string keys in insertion order.
assert.sameValue(
  JSON.stringify({ b: 1, 2: 2, a: 3, 1: 4, 10: 5 }),
  '{"1":4,"2":2,"10":5,"b":1,"a":3}'
);
assert.sameValue(JSON.stringify([1, , 3]), "[1,null,3]");

// Number formatting edges.
assert.sameValue(JSON.stringify(-0), "0");
assert.sameValue(JSON.stringify(NaN), "null");
assert.sameValue(JSON.stringify(Infinity), "null");
assert.sameValue(JSON.stringify(1e21), "1e+21");
assert.sameValue(JSON.stringify(1e20), "100000000000000000000");
assert.sameValue(JSON.stringify(123456789012345680000), "123456789012345680000");
assert.sameValue(JSON.stringify(0.000001), "0.000001");
assert.sameValue(JSON.stringify(1e-7), "1e-7");

// String escapes, including lone surrogates and pairs split across concat segments.
assert.sameValue(JSON.stringify('a"b\\c\nd\tef'), '"a\\"b\\\\c\\nd\\te\\u0001f"');
assert.sameValue(JSON.stringify("\ud800"), '"\\ud800"');
assert.sameValue(JSON.stringify("\ud83d" + "\ude00"), '"\u{1f600}"');
assert.sameValue(JSON.stringify("éĀ"), '"éĀ"');

// Side-effect-capable shapes fall back to the generic serializer exactly.
assert.sameValue(JSON.stringify({ toJSON: () => "X" }), '"X"');
assert.sameValue(JSON.stringify(new Date(0)), '"1970-01-01T00:00:00.000Z"');
assert.sameValue(JSON.stringify({ a: new Number(3) }), '{"a":3}');

let getterCalls = 0;
const withGetter = { x: { y: 1 } };
Object.defineProperty(withGetter, "g", {
  enumerable: true,
  get() {
    getterCalls++;
    return 9;
  },
});
assert.sameValue(JSON.stringify(withGetter), '{"x":{"y":1},"g":9}');
assert.sameValue(getterCalls, 1);

const cyclic = { a: 1 };
cyclic.self = cyclic;
assert.throws(TypeError, () => JSON.stringify(cyclic));
assert.throws(TypeError, () => JSON.stringify({ a: 1n }));

// Prototype pollution is observed, not bypassed.
Object.prototype.toJSON = function () {
  return "polluted";
};
try {
  assert.sameValue(JSON.stringify({ a: 1 }), '"polluted"');
} finally {
  delete Object.prototype.toJSON;
}
Array.prototype[1] = "holefill";
try {
  assert.sameValue(JSON.stringify([0, , 2]), '[0,"holefill",2]');
} finally {
  delete Array.prototype[1];
}
assert.sameValue(JSON.stringify([0, , 2]), "[0,null,2]");

// Shared (non-cyclic) references serialize at each occurrence.
const shared = { v: 1 };
assert.sameValue(JSON.stringify({ a: shared, b: shared }), '{"a":{"v":1},"b":{"v":1}}');

// Replacer and space arguments keep generic behavior.
assert.sameValue(JSON.stringify({ a: 1, b: 2 }, ["b"]), '{"b":2}');
assert.sameValue(JSON.stringify({ a: [1] }, null, 2), '{\n  "a": [\n    1\n  ]\n}');
