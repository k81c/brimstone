/*---
description: >
  Fast builtin calls (String.prototype.slice, RegExp.prototype.exec)
  write their result to the destination register captured before the
  call. The builtin may allocate and trigger a moving GC that
  relocates the caller's bytecode, so re-reading the destination
  operand from the instruction afterwards can decode a stale operand
  and overwrite an unrelated stack slot (observed as the saved frame
  pointer). Regression test for the jshint segfault: run under GC
  stress so collections move bytecode during these calls.
---*/

var scanner = {
  input: "",
  char: 0,
  skip: function (n) {
    if (!n) n = 1;
    this.char += n;
    this.input = this.input.slice(n);
  },
  scanKeyword: function () {
    var match = /^[a-zA-Z_$][a-zA-Z0-9_$]*/.exec(this.input);
    if (!match) return null;
    return { type: "Keyword", value: match[0] };
  }
};

var total = 0;
for (var i = 0; i < 2000; i++) {
  scanner.input = "keyword" + i + " rest of the input string";
  scanner.char = 0;
  var token = scanner.scanKeyword();
  assert.sameValue(token.type, "Keyword");
  assert.sameValue(token.value, "keyword" + i);
  scanner.skip(token.value.length);
  assert.sameValue(scanner.char, token.value.length);
  assert.sameValue(scanner.input, " rest of the input string");
  total += token.value.length;
  // Allocation churn so collections regularly move bytecode while
  // the fast builtin calls above are on the stack.
  var junk = [];
  for (var j = 0; j < 50; j++) junk.push({ a: j, b: "x".repeat(j) });
  total += junk.length;
}
assert(total > 0);
