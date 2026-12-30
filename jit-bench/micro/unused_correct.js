// Blocks that had not run when a function was compiled, and call sites that wait
// for an inline plan while they already call native code. Prints one checksum per
// case; the output has to be the same in every mode.
let failures = 0;
function check(name, actual, expected) {
  if (actual !== expected) { failures++; console.log("FAIL", name, actual, expected); }
}

// A branch that starts to run late, often enough to be compiled in.
const config = { late: 0, step: 1 };
function lateBranch(i) {
  let s = i;
  if (i > 3000) { config.late += config.step; s += config.late; } else { s -= 1; }
  return s;
}
let sum = 0;
for (let i = 0; i < 6000; i++) sum += lateBranch(i);
check("late branch", sum, 22492499);

// The unused block has an exception, a finally block and a rethrow.
const thrower = { boom(i) { if (i % 7 === 0) throw new Error("x" + i); return i; } };
function lateThrow(i, on) {
  let s = 0;
  try { s += on ? thrower.boom(i) : 1; } catch (e) { s += e.message.length; } finally { s += config.step; }
  return s;
}
sum = 0;
for (let i = 0; i < 4000; i++) sum += lateThrow(i, i >= 2000);
check("late throw", sum, 5148573);

// A loop, entered in its first call, that is followed by others.
function loops(n) {
  const a = [];
  for (let i = 0; i < n; i++) a.push(i);
  let s = 0;
  for (let i = 0; i < n; i++) s += a.map((x) => x + 1)[i];
  const o = { x: 1, get y() { return this.x + 1; } };
  do { s += o.y; o.x++; } while (o.x < n);
  for (const k in o) s += k.length;
  return s;
}
check("later loops", loops(500), 250501);

// Properties that no cache remembers look unused although they run.
function uncached(n) {
  let s = 0;
  for (let i = 0; i < n; i++) {
    s += (i * 0.5).toFixed(1).length + [i, i].length;
    if (i % 3 === 0) s += (i).toString(16).length;
    s += ({ ["k" + (i % 40)]: 1 }).k7 === undefined ? 1 : 2;
  }
  return s;
}
check("uncached", uncached(3000), 27763);

// The jump of an unused block goes back into the loop, or out of two of them.
function jumps(n, mode) {
  let s = 0;
  outer: for (let i = 0; i < n; i++) {
    for (let j = 0; j < 4; j++) {
      if (mode.kind === 1 && j === 2) { s += mode.a; continue outer; }
      if (mode.kind === 2 && i === 50) { s += mode.b; break outer; }
      switch (mode.kind) { case 0: s++; break; case 1: s += 2; break; default: s += mode.c; }
    }
  }
  return s;
}
sum = 0;
for (let r = 0; r < 300; r++) sum += jumps(60, { kind: 0, a: 1, b: 2, c: 3 });
for (let r = 0; r < 300; r++) sum += jumps(60, { a: 1, kind: 1, b: 2, c: 3 });
for (let r = 0; r < 300; r++) sum += jumps(60, { a: 1, b: 2, kind: 2, c: 3 });
check("jumps", sum, 342600);

// Generators and async functions with a part that runs late.
function* gen(n, p) { for (let i = 0; i < n; i++) { if (i > n / 2) yield p.x + i; else yield i; } }
sum = 0;
for (let r = 0; r < 200; r++) for (const v of gen(30, { x: r })) sum += v;
check("generator", sum, 365600);

// A site waits for a plan while its target, receiver shape and arguments change.
class A { constructor(v) { this.v = v; } get(d) { this.v += d; return this.v & 255; } }
class B { constructor(v) { this.w = 0; this.v = v; } }
B.prototype.get = A.prototype.get;
function site(o, d) { let s = 0; for (let i = 0; i < 20; i++) s += o.get(d); return s; }
sum = 0;
const objects = [new A(1), new B(2), new A(3), { v: 5, get(d) { return d * 2; } }];
for (let i = 0; i < 4000; i++) sum += site(objects[i < 1500 ? 0 : i % 4], i & 3);
check("changing site", sum, 9582410);

// The same through call, apply and a getter, with too few and too many arguments.
function small(a, b) { return this.k + (a | 0) + (b | 0); }
const holder = { k: 2, get g() { return this.k * 3; } };
function reflective(i) {
  return small.call(holder, i) + small.apply(holder, [i, 1]) + small.call(holder, 1, 2, i) + holder.g;
}
sum = 0;
for (let i = 0; i < 5000; i++) { if (i === 4000) holder.k = 3; sum += reflective(i); }
check("reflective", sum, 25081000);

// Recursion through a waiting site, and an exception out of it.
function depth(n, limit) { if (n === limit.at) throw new RangeError("at" + n); return n <= 0 ? 0 : 1 + depth(n - 1, limit); }
sum = 0;
for (let i = 0; i < 1500; i++) {
  try { sum += depth(i % 40, i > 1000 ? { at: 3 } : { at: -1 }); } catch (e) { sum += e.message.length; }
}
check("recursion", sum, 20922);

// A lastIndex past 32 bits is past the end of every string.
const dot = /./g, stick = /./y, far = [2 ** 32 + 3, 2 ** 32, 2 ** 53 - 1, 5, 2];
sum = 0;
for (let i = 0; i < 4000; i++) {
  dot.lastIndex = stick.lastIndex = far[i % 5];
  if (dot.exec("test") !== null) sum++;
  if (stick.test("test")) sum++;
  dot.lastIndex = far[i % 5];
  if (dot.test("test")) sum++;
}
check("far lastIndex", sum, 2400);

// A handler reads what was written before the exception, although the write that
// threw would have replaced it.
let bad = 0;
const boom = { valueOf() { throw new Error("v"); } };
function addLate(o) { let r = 1, q = 0; try { r = 2; r = o + 1; } catch { q = r; } return q; }
function useEarly(i) { let t = 5; try { t = 7; t = late; } catch { return t; } let late = i; return late; }
function cmp(o) { let r = 1; try { r = 3; r = o < 1; } catch { return r; } return 0; }
for (let i = 0; i < 6000; i++) {
  const o = i % 3 === 2 ? boom : i;
  if (addLate(o) !== (o === boom ? 2 : 0)) bad++;
  if (useEarly(i) !== 7) bad++;
  if (cmp(o) !== (o === boom ? 3 : 0)) bad++;
}
class D extends Object { constructor() { let t = 1; try { t = this; } catch {} if (t !== 1) bad++; super(); } }
for (let i = 0; i < 6000; i++) new D();
check("write before a throw", bad, 0);

if (failures !== 0) throw new Error(failures + " failures");
console.log("ok");
