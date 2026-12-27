/*---
description: >
  Array.prototype.sort returns the object without accessing its elements if its
  length is at most one.
---*/

for (var length of [0, 1, -1, NaN]) {
  var log = [];
  var target = { length, 0: "a" };
  var proxy = new Proxy(target, {
    has(target, key) {
      log.push("has " + String(key));
      return Reflect.has(target, key);
    },
    get(target, key, receiver) {
      log.push("get " + String(key));
      return Reflect.get(target, key, receiver);
    },
    set(target, key, value, receiver) {
      log.push("set " + String(key));
      return Reflect.set(target, key, value, receiver);
    },
    deleteProperty(target, key) {
      log.push("delete " + String(key));
      return Reflect.deleteProperty(target, key);
    },
  });

  assert.sameValue(Array.prototype.sort.call(proxy), proxy, "returns the object");
  assert.sameValue(log.join(), "get length", "only reads the length");
}

// Elements are not written, so frozen arrays can be sorted
var frozen = Object.freeze([1]);
assert.sameValue(frozen.sort(), frozen, "frozen array");
assert.throws(TypeError, () => Object.freeze([1, 2]).sort(), "longer frozen array");

// A hole is not deleted or filled
var hole = [,];
Array.prototype[0] = "inherited";
try {
  hole.sort();
  assert.sameValue(Object.hasOwn(hole, 0), false, "hole");
} finally {
  delete Array.prototype[0];
}

// The comparator is still validated, and before the length is read
assert.throws(TypeError, () => [].sort(null), "invalid comparator");
var throwingLength = {
  get length() {
    throw new Test262Error("length must not be read");
  },
};
assert.throws(
  TypeError,
  () => Array.prototype.sort.call(throwingLength, null),
  "invalid comparator, before the length"
);

// Objects are still converted
assert.sameValue(typeof Array.prototype.sort.call(1), "object", "primitive");
assert.throws(TypeError, () => Array.prototype.sort.call(null), "null");
