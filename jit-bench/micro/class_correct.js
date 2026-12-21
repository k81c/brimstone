"use strict";
let fails = 0;
function eq(a, b, msg) { if (!Object.is(a, b)) { fails++; console.log("FAIL", msg, a, b); } }
class Counter {
  constructor(start) { this.value = start; this.history = []; }
  inc(d) { this.value += d; this.history.push(this.value); return this.value; }
}
class Point {
  constructor(x, y) { this.x = x; this.y = y; }
  dist2() { return this.x * this.x + this.y * this.y; }
  move(dx, dy) { this.x += dx; this.y += dy; return this; }
}
// hot loops to mature plans
let s = 0;
for (let k = 0; k < 3000; k++) {
  const c = new Counter(k), p = new Point(3, 4);
  for (let i = 0; i < 100; i++) { c.inc(i % 7); p.move(1, -1); }
  s += c.value + p.dist2() + c.history.length;
}
eq(s, 65158500, "hot checksum");
// non-numeric arg after deferred store (miss must not double-apply)
const c1 = new Counter(10);
for (let i = 0; i < 200; i++) c1.inc(1);
eq(c1.inc("5"), "2105", "string arg concat once");
eq(c1.value, "2105", "value after string arg");
eq(c1.history.length, 201, "history after string arg");
eq(c1.history[200], "2105", "history tail");
// object with valueOf: coercion runs once, side effect once
let calls = 0;
const c2 = new Counter(0);
for (let i = 0; i < 200; i++) c2.inc(1);
eq(c2.inc({ valueOf() { calls++; return 5; } }), 205, "valueOf result");
eq(calls, 1, "valueOf once");
// push override after mature: generic path, deferred store still applied once
const c3 = new Counter(0);
for (let i = 0; i < 200; i++) c3.inc(2);
let pushed = 0;
c3.history.push = function (v) { pushed++; return Array.prototype.push.call(this, v * 10); };
eq(c3.inc(1), 401, "override inc result");
eq(pushed, 1, "override push once");
eq(c3.history[c3.history.length - 1], 4010, "override push value");
delete c3.history.push;
eq(c3.inc(1), 402, "after delete override");
// prototype method mutation after mature
const p1 = new Point(1, 2);
for (let i = 0; i < 200; i++) p1.move(1, 1);
const origMove = Point.prototype.move;
Point.prototype.move = function (dx, dy) { this.x += dx * 100; return this; };
p1.move(1, 1);
eq(p1.x, 301, "proto mutation x");
eq(p1.y, 202, "proto mutation y unchanged");
Point.prototype.move = origMove;
p1.move(1, 1);
eq(p1.x, 302, "proto restored");
// subclass with extra field / overridden method
class Point3 extends Point {
  constructor(x, y, z) { super(x, y); this.z = z; }
  move(dx, dy) { this.z += dx; return super.move(dx, dy); }
}
const p3 = new Point3(0, 0, 0);
for (let i = 0; i < 200; i++) p3.move(1, 2);
eq(p3.x, 200, "subclass x"); eq(p3.y, 400, "subclass y"); eq(p3.z, 200, "subclass z");
// getter on prototype for x (own data shadows), then delete own -> getter
const p2 = new Point(5, 6);
for (let i = 0; i < 200; i++) p2.move(0, 0);
eq(p2.dist2(), 61, "dist2 own");
class WithW { constructor() { this.a = 1; this.b = 2; } sum() { return this.a + this.b + this.w; } }
Object.defineProperty(WithW.prototype, "w", { get() { return 42; } });
const w = new WithW();
let wsum = 0;
for (let i = 0; i < 200; i++) wsum += w.sum();
eq(wsum, 200 * 45, "proto getter via generic");
// frozen instance: move must throw in strict mode, state unchanged
const pf = new Point(1, 1);
for (let i = 0; i < 200; i++) pf.move(1, 0);
Object.freeze(pf);
let threw = false;
try { pf.move(1, 1); } catch (e) { threw = e instanceof TypeError; }
eq(threw, true, "frozen move throws");
eq(pf.x, 201, "frozen x unchanged");
// exception identity from valueOf
const sentinel = new Error("boom");
const c4 = new Counter(0);
for (let i = 0; i < 200; i++) c4.inc(1);
let caught = null;
try { c4.inc({ valueOf() { throw sentinel; } }); } catch (e) { caught = e; }
eq(caught, sentinel, "exception identity");
eq(c4.value, 200, "value unchanged after throw");
eq(c4.history.length, 200, "history unchanged after throw");
// polymorphic receivers at same call site
function callMove(p) { return p.move(1, 1); }
const pa = new Point(0, 0), pb = { x: 0, y: 0, move(dx, dy) { this.x += dx * 3; this.y += dy * 3; return this; } };
for (let i = 0; i < 300; i++) { callMove(pa); callMove(pb); }
eq(pa.x, 300, "poly point"); eq(pb.x, 900, "poly object");
// double fields
const pd = new Point(0.5, 1.5);
for (let i = 0; i < 200; i++) pd.move(0.25, -0.5);
eq(pd.x, 50.5, "double x"); eq(pd.y, -98.5, "double y");
console.log(fails === 0 ? "all ok" : fails + " failures");
