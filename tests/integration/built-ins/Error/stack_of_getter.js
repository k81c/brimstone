/*---
description: >
  The stack of an error can be formatted if it has a getter. Getter names are concatenated, so
  formatting one allocates, which must not invalidate the rest of the stack.
---*/

const getter = Object.getOwnPropertyDescriptor(DataView.prototype, 'byteLength').get;

function callGetter() {
  getter.call(1);
}

let error;
try {
  callGetter();
} catch (e) {
  error = e;
}

const lines = error.stack.split('\n').filter((line) => line.startsWith('  at '));
assert.sameValue(lines[0], '  at get byteLength (<native>)');
assert.sameValue(lines[1], '  at call (<native>)');
assert(/^  at callGetter \(.*:\d+:\d+\)$/.test(lines[2]), lines[2]);
assert(/^  at <\w+> \(.*:\d+:\d+\)$/.test(lines[3]), lines[3]);
