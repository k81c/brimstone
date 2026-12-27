/*---
description: Array.prototype.fill does nothing if the end is before the start.
includes: [compareArray.js]
---*/

assert.compareArray([0, 1, 2, 3, 4].fill(8, -1, -3), [0, 1, 2, 3, 4], "integers");
assert.compareArray([0.5, 1.5, 2.5].fill(8, 2, 1), [0.5, 1.5, 2.5], "doubles");
assert.compareArray(["a", "b"].fill("c", 10, 0), ["a", "b"], "strings");
assert.compareArray([0, 1].fill(8, 1, 1), [0, 1], "equal start and end");
assert.compareArray([].fill(8, 1, 0), [], "empty array");
