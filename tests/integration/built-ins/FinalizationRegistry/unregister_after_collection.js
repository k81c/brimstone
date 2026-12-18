/*---
description: >
  A cell whose target was collected can still be unregistered before its cleanup job runs,
  in which case the cleanup callback must not be invoked.
flags: [async]
---*/

var called = [];

var registry = new FinalizationRegistry((heldValue) => called.push(heldValue));

var token = {};
var key = {};
var keyRef = (() => new WeakRef(key))();

(() => {
  registry.register(key, "heldValue", token);
})();

// Drop the only strong reference to the target and collect it. The cell is kept in the
// registry with an empty target, awaiting its cleanup job.
(() => {
  key = null;
  $262.gc();

  assert.sameValue(keyRef.deref(), undefined);
})();

// The cell is still registered, so unregister succeeds and removes it before the cleanup
// job runs.
assert.sameValue(registry.unregister(token), true);

// A second collection must not re-enqueue a cleanup job for an already-empty cell.
$262.gc();

// After the task queue is drained the cleanup job finds no cell, so no callback fires.
Promise.resolve().then(() => {
  assert.sameValue(called.length, 0);
}).then($DONE, $DONE);
