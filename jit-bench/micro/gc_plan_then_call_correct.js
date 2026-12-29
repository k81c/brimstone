// An inlined builtin collects garbage and then leaves the call to the ordinary
// path. The callee must not return into bytecode that has moved. Each long
// result takes much of the heap, so that the callee soon collects as well.
let text = "aO";
const replace = () => text.replace(/O/g, "0");
function caller(n) {
  let length = 0, sum = 0;
  for (let i = 0; i < n; i++) { length = replace().length; sum += i; }
  return sum + length;
}
for (let round = 0; round < 5; round++) {
  text = "aO";
  for (let i = 0; i < 300; i++) if (caller(20) !== 192) throw new Error("short " + caller(20));
  // Garbage before the functions, for them to move.
  const move = (0, eval)("(function() { return " + round + "; })");
  for (const size of [300000, 700000, 1100000, 1500000]) {
    text = "a".repeat(size) + "O";
    const result = caller(20);
    if (result !== 191 + size) throw new Error(size + ": " + result);
  }
  if (move() !== round) throw new Error("move");
}
console.log("ok");
