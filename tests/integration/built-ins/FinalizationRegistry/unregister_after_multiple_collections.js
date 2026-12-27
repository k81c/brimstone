/*---
description: >
  The unregister token of a cell whose target was collected stays valid when more
  collections run before the cleanup job.
flags: [async]
---*/

var called = [];

var registry = new FinalizationRegistry((heldValue) => called.push(heldValue));

var token = {};
var symbolToken = Symbol("token");

(() => {
  registry.register({}, "object token", token);
  registry.register({}, "symbol token", symbolToken);
  registry.register({}, "dead token", {});
  registry.register({}, "no token");
})();

// The first collection clears the targets. The tokens move in every collection.
$262.gc();
$262.gc();
$262.gc();

assert.sameValue(registry.unregister({}), false, "unknown token");
assert.sameValue(registry.unregister(token), true, "object token");
assert.sameValue(registry.unregister(symbolToken), true, "symbol token");
assert.sameValue(registry.unregister(token), false, "already unregistered");

// Only the cells that were not unregistered are cleaned up
Promise.resolve().then(() => {
  assert.sameValue(called.sort().join(), "dead token,no token");
}).then($DONE, $DONE);
