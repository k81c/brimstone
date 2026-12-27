/*---
description: >
  The unregister token of a cell whose target was collected stays valid when more
  collections run before the cleanup job.
flags: [async]
---*/

var called = [];
var registries = [];

// A token that was not updated can be right by chance after an odd number of collections, since
// the heap has two semispaces. So check every number of collections.
for (let numCollections = 1; numCollections <= 4; numCollections++) {
  const registry = new FinalizationRegistry((heldValue) => called.push(heldValue));
  registries.push(registry);

  const token = {};
  const symbolToken = Symbol("token");

  (() => {
    registry.register({}, "object token", token);
    registry.register({}, "symbol token", symbolToken);
    registry.register({}, "dead token", {});
    registry.register({}, "no token");
  })();

  // The first collection clears the targets. The tokens move in every collection.
  for (let i = 0; i < numCollections; i++) {
    $262.gc();
  }

  const message = " after " + numCollections + " collections";
  assert.sameValue(registry.unregister({}), false, "unknown token" + message);
  assert.sameValue(registry.unregister(token), true, "object token" + message);
  assert.sameValue(registry.unregister(symbolToken), true, "symbol token" + message);
  assert.sameValue(registry.unregister(token), false, "already unregistered" + message);
}

// Only the cells that were not unregistered are cleaned up
Promise.resolve().then(() => {
  assert.sameValue(called.filter((value) => value === "dead token").length, 4);
  assert.sameValue(called.filter((value) => value === "no token").length, 4);
  assert.sameValue(called.length, 8);
}).then($DONE, $DONE);
