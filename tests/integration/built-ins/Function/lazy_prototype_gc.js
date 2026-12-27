/*---
description: >
  The prototype, name and length of a function are correct if the garbage
  collector runs while they are created.
---*/

// Enough functions for the heap to grow, which can happen at any of the allocations
var functions = [];
for (var i = 0; i < 5000; i++) {
  var f = i % 3 === 0 ? function named(a, b) {} : i % 3 === 1 ? function* named(a, b) {} : async function* named(a, b) {};
  var prototype = f.prototype;

  if (typeof prototype !== "object" || f.name !== "named" || f.length !== 2) {
    throw new Test262Error("wrong properties at " + i);
  }
  if (i % 3 === 0 && prototype.constructor !== f) {
    throw new Test262Error("wrong constructor at " + i);
  }

  functions.push(f);
}

assert.sameValue(functions.length, 5000);
