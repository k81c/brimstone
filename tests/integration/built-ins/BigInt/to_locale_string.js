/*---
description: BigInt.prototype.toLocaleString is an own method returning the decimal string.
---*/

const desc = Object.getOwnPropertyDescriptor(BigInt.prototype, 'toLocaleString');
assert.notSameValue(desc, undefined);
assert.sameValue(typeof desc.value, 'function');
assert.sameValue(desc.writable, true);
assert.sameValue(desc.enumerable, false);
assert.sameValue(desc.configurable, true);
assert.sameValue(desc.value.length, 0);
assert.sameValue(Object.prototype.hasOwnProperty.call(BigInt.prototype, 'toLocaleString'), true);
assert.sameValue(BigInt.prototype.toLocaleString, desc.value);

assert.sameValue((10n).toLocaleString(), '10');
assert.sameValue((-5n).toLocaleString(), '-5');
assert.sameValue((0n).toLocaleString(), '0');
assert.sameValue(BigInt('9007199254740993').toLocaleString(), '9007199254740993');

// Receiver must be a BigInt (or a BigInt object).
assert.throws(TypeError, () => BigInt.prototype.toLocaleString.call(1));
assert.throws(TypeError, () => BigInt.prototype.toLocaleString.call('x'));
assert.sameValue(Object(7n).toLocaleString(), '7');

// Extra arguments are ignored.
assert.sameValue((10n).toLocaleString('de-DE'), '10');
