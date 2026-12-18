/*---
description: >
  Number.prototype.toString with a non-decimal radix produces the shortest round-tripping
  representation (ECMA-262 Number::toString step 5 / step 6).
---*/

// Report's minimal reproduction.
assert.sameValue((0.5).toString(2), '0.1');
assert.sameValue((0.1).toString(2), '0.0001100110011001100110011001100110011001100110011001101');
assert.sameValue((0.1).toString(16), '0.1999999999999a');
assert.sameValue((1.5).toString(2), '1.1');

// Control cases that were already correct.
assert.sameValue((255).toString(16), 'ff');
assert.sameValue((0.5).toString(10), '0.5');
assert.sameValue((123456789).toString(36), '21i3v9');

// Simple exact cases.
assert.sameValue((0).toString(2), '0');
assert.sameValue((-0).toString(2), '0');
assert.sameValue((-0.5).toString(2), '-0.1');
assert.sameValue((0.75).toString(2), '0.11');
assert.sameValue((0.25).toString(8), '0.2');
assert.sameValue((2).toString(2), '10');

// (0.1).toString(2) must denote the double 0.1 exactly:
// 0.1 == 3602879701896397 / 2^55, and the printed 55-bit fraction is that value.
(() => {
  const fractionBits = '0001100110011001100110011001100110011001100110011001101';
  let num = 0n;
  for (const ch of fractionBits) num = num * 2n + BigInt(ch);
  assert.sameValue(num, 3602879701896397n);
})();

// Integer-valued doubles must round-trip through every radix 2..=36.
const DIGITS = '0123456789abcdefghijklmnopqrstuvwxyz';
function parseIntegerRadix(str, radix) {
  let value = 0n;
  const r = BigInt(radix);
  for (const ch of str) {
    value = value * r + BigInt(DIGITS.indexOf(ch));
  }
  return value;
}
for (const x of [1e21, 2 ** 53, 1.5e30, 123456789, 255]) {
  for (let radix = 2; radix <= 36; radix++) {
    // Radix 10 uses the pre-existing decimal path (which switches to exponential notation
    // for large values) and is covered by to_string.js; this loop checks the radix != 10 path.
    if (radix === 10) continue;
    const str = x.toString(radix);
    assert.sameValue(str.includes('.'), false, `${x} in radix ${radix}`);
    assert.sameValue(Number(parseIntegerRadix(str, radix)), x, `${x} in radix ${radix}`);
  }
}
