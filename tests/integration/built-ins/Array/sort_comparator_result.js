/*---
description: >
  The result of a sort comparator is converted to a number before it is checked
  for NaN, so any value that converts to NaN means that the elements are equal.
includes: [compareArray.js]
---*/

function testComparator(comparator, message) {
  var input = [2, 0, 3, 0, 1];

  assert.compareArray(input.slice().sort(comparator), input, message + ": Array sort");
  assert.compareArray(input.toSorted(comparator), input, message + ": Array toSorted");
  assert.compareArray(
    Array.from(new Float64Array(input).sort(comparator)),
    input,
    message + ": TypedArray sort"
  );
  assert.compareArray(
    Array.from(new Float64Array(input).toSorted(comparator)),
    input,
    message + ": TypedArray toSorted"
  );
}

testComparator(() => NaN, "NaN");
testComparator(() => undefined, "undefined");
testComparator(() => "not a number", "string");
testComparator(() => ({}), "object");
testComparator(() => ({ valueOf: () => NaN }), "valueOf returns NaN");
testComparator(() => null, "null");

// Results that convert to other numbers are still used
assert.compareArray([2, 3, 1].sort((a, b) => String(a - b)), [1, 2, 3], "numeric strings");
assert.compareArray(
  [2, 3, 1].sort((a, b) => ({ valueOf: () => b - a })),
  [3, 2, 1],
  "numeric valueOf"
);

// Errors in the conversion are propagated
assert.throws(TypeError, () => [1, 2].sort(() => Symbol()), "Array: symbol");
assert.throws(TypeError, () => new Int8Array([1, 2]).sort(() => 1n), "TypedArray: BigInt");
