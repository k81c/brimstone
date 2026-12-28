// Shapes that dominate real libraries and that bench.js/realworld.js do not
// contain. Each one isolates a reason for the JIT to lose; compare a run with
// and without --jit. See APP_GAP.md.
const ITEMS = [];
for (let i = 0; i < 64; i++) ITEMS.push({ kind: i % 7, start: i, end: i + 3, flags: i & 5, next: null });

// 1. Calls every few bytecodes between functions too large to inline.
class Walker {
  constructor() { this.pos = 0; this.depth = 0; this.out = 0; this.flags = 0; }
  enter(n) { this.depth = this.depth + 1; if (n.flags & 1) this.flags |= n.kind; else this.flags &= ~n.kind; this.pos = n.start; return this.depth; }
  leave(n) { this.depth = this.depth - 1; if (n.flags & 4) this.out = (this.out + n.end) | 0; else this.out = (this.out ^ n.start) | 0; return this.depth; }
  check(n) { if (n.kind === 3) return n.end - n.start; if (n.kind === 5) return n.start; if (this.flags > 6) return 1; return 0; }
  visit(n) { const d = this.enter(n); let r = this.check(n); if (r > 2) r = this.check(ITEMS[r & 63]); this.out = (this.out + r + d) | 0; return this.leave(n); }
}
function callDense(n) {
  const w = new Walker();
  for (let i = 0; i < n; i++) w.visit(ITEMS[i & 63]);
  return w.out;
}

// 2. The same work below Function.prototype.call, as in recursive descent parsers.
function descend(depth, n) {
  if (depth === 0) return callDense(n);
  return (function () { return descend(depth - 1, n); }).call(null);
}

// 3. One call site with more targets than an inline plan can hold.
const HANDLERS = [];
for (let i = 0; i < 12; i++) {
  HANDLERS.push(new Function("n", "s", `s = (s + n.start) | 0; s = (s ^ ${i}) | 0; s = (s + n.end) | 0; return (s * 3 + n.kind) | 0;`));
}
function manyTargets(n) {
  let s = 0;
  for (let i = 0; i < n; i++) s = HANDLERS[i % 12](ITEMS[i & 63], s);
  return s;
}

// 4. Functions that get warm but never hot: compile time is not repaid.
let generation = 0;
function warmFunctions(count) {
  let s = 0;
  generation++;
  for (let f = 0; f < count; f++) {
    const fn = new Function("n", "s", `
      if (n.kind === ${f % 7}) s = (s + n.start) | 0; else s = (s ^ n.end) | 0;
      if (n.flags & 1) { s = (s + ${f}) | 0; n.next = null; }
      for (let i = 0; i < 2; i++) s = (s + (n.start << i) + ${generation}) | 0;
      return s;`);
    for (let i = 0; i < 90; i++) s = fn(ITEMS[i & 63], s);
  }
  return s;
}

// 5. Tiny functions, which are rejected as entries.
let current = 1;
function token() { return current; }
function isToken(k) { return token() === k; }
function tinyFunctions(n) {
  let s = 0;
  for (let i = 0; i < n; i++) { current = i & 3; if (isToken(1)) s++; else if (isToken(2)) s += 2; }
  return s;
}

for (const [name, fn] of [
  ["callDense", () => callDense(60000)],
  ["nestedCall", () => descend(3, 60000)],
  ["manyTargets", () => manyTargets(200000)],
  ["warmFunctions", () => warmFunctions(300)],
  ["tinyFunctions", () => tinyFunctions(300000)],
]) {
  const first = Date.now();
  let value = fn();
  let best = Infinity;
  const once = Date.now() - first;
  for (let r = 0; r < 5; r++) {
    const start = Date.now();
    value = fn();
    best = Math.min(best, Date.now() - start);
  }
  console.log(name, "first", once, "best", best, "value", value);
}
