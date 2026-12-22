// Chain-construct correctness (round E2): inline receiver
// allocation + frame push for base constructors, with every
// guard-miss shape falling back to the generic construct.
// Run under interp, --jit, --jit-gc-stress, --jit-direct-gc-stress.
"use strict";
let sum = 0;
function check(cond, tag) { if (!cond) throw new Error("fail " + tag); }

// Base class + ordinary function, hot loop (chain path).
class Point {
  constructor(x, y) { this.x = x; this.y = y; }
  dist2() { return this.x * this.x + this.y * this.y; }
}
function Fn(x, y) { this.x = x; this.y = y; }
for (let i = 0; i < 20000; i++) {
  const p = new Point(i, i + 1);
  const q = new Fn(i, 2);
  sum += p.x + q.y;
  if (i === 19999) {
    check(p instanceof Point && Object.getPrototypeOf(p) === Point.prototype, "proto");
    check(p.dist2() === i * i + (i + 1) * (i + 1), "method");
    check(Object.getPrototypeOf(q) === Fn.prototype, "fn proto");
  }
}

// Return-object override and return-primitive (receiver wins).
function Override() { this.a = 1; return { a: 99 }; }
function Primitive() { this.a = 7; return 42; }
class ClassOverride { constructor() { this.a = 1; return { a: 55 }; } }
for (let i = 0; i < 5000; i++) {
  sum += new Override().a + new Primitive().a + new ClassOverride().a;
  check(!(new Override() instanceof Override), "override proto");
  check(new Primitive() instanceof Primitive, "primitive proto");
}

// new.target is read by the callee.
function NT() { this.nt = new.target; }
class CNT { constructor() { this.nt = new.target; } }
for (let i = 0; i < 5000; i++) {
  check(new NT().nt === NT, "new.target fn");
  check(new CNT().nt === CNT, "new.target class");
}

// Prototype reassignment mid-loop: guard must miss and pick up
// the new prototype; adding a method to the prototype object
// itself must be visible without a miss.
function Mut() { this.v = 1; }
let firstProto = Mut.prototype;
for (let i = 0; i < 5000; i++) {
  if (i === 2500) {
    Mut.prototype = { v: 2, tag: "new" };
  }
  const m = new Mut();
  if (i < 2500) check(Object.getPrototypeOf(m) === firstProto, "old proto");
  else check(Object.getPrototypeOf(m) === Mut.prototype && m.tag === "new", "new proto");
  sum += m.v;
}
Mut.prototype.extra = function () { return 3; };
check(new Mut().extra() === 3, "proto method added");

// Constructor shape change (own property added) and prototype
// deletion fall back cleanly.
function Shapey() { this.s = 1; }
for (let i = 0; i < 5000; i++) {
  if (i === 2500) Shapey.added = true;
  sum += new Shapey().s;
}
function DelProto() { this.d = 1; }
for (let i = 0; i < 100; i++) sum += new DelProto().d;
DelProto.prototype = 42;
check(Object.getPrototypeOf(new DelProto()) === Object.prototype, "non-object proto");
DelProto.prototype = { marker: 9 };
check(new DelProto().marker === 9, "proto replaced again");

// Derived classes and subclass new.target stay generic but exact.
class Base { constructor(x) { this.x = x; } }
class Derived extends Base { constructor(x) { super(x + 1); this.y = x; } }
for (let i = 0; i < 5000; i++) {
  const d = new Derived(i);
  sum += d.x + d.y;
  check(d instanceof Derived && d instanceof Base, "derived instanceof");
}
const reflected = Reflect.construct(Base, [5], Derived);
check(reflected.x === 5 && Object.getPrototypeOf(reflected) === Derived.prototype, "reflect");
check(Reflect.construct(Base, [6]).x === 6, "reflect same");

// Bound, proxy, and builtin constructors.
const BoundPoint = Point.bind(null, 3, 4);
for (let i = 0; i < 1000; i++) sum += new BoundPoint().x;
const ProxyPoint = new Proxy(Point, {});
for (let i = 0; i < 1000; i++) sum += new ProxyPoint(1, 2).y;
for (let i = 0; i < 1000; i++) {
  sum += new Map([[i, i]]).size + new Array(3).length + new Set([i]).size;
}

// Polymorphic construct site alternating constructors.
class A { constructor() { this.k = 1; } }
class B { constructor() { this.k = 2; } }
for (let i = 0; i < 10000; i++) {
  const C = (i & 1) ? A : B;
  const o = new C();
  check(o.k === ((i & 1) ? 1 : 2), "poly");
  check(o instanceof C, "poly proto");
  sum += o.k;
}

// Exception in constructor, caught by caller; frame state intact.
class Boom { constructor(x) { this.x = x; if (x % 1000 === 999) throw new RangeError("boom" + x); } }
let caught = 0;
for (let i = 0; i < 5000; i++) {
  try { sum += new Boom(i).x; } catch (e) { caught++; check(e instanceof RangeError, "boom type"); }
}
check(caught === 5, "boom count");

// Private fields/methods and class fields.
class Vault {
  #secret = 41;
  plain = 1;
  constructor() { this.plain += 1; }
  reveal() { return this.#secret + this.plain; }
  static make() { return new Vault(); }
}
for (let i = 0; i < 5000; i++) sum += Vault.make().reveal();

// Arguments object, rest, defaults, extra/missing args.
function Args(a, b = 10, ...rest) {
  this.total = a + b + rest.length + arguments.length;
}
for (let i = 0; i < 5000; i++) {
  sum += new Args(1).total + new Args(1, 2, 3, 4).total;
}

// Nested construct: constructor constructs another instance.
class Inner { constructor(v) { this.v = v; } }
class Outer { constructor(v) { this.inner = new Inner(v * 2); } }
for (let i = 0; i < 10000; i++) sum += new Outer(i).inner.v;

// Recursive construct.
class Node2 {
  constructor(depth) { this.child = depth > 0 ? new Node2(depth - 1) : null; this.depth = depth; }
}
for (let i = 0; i < 2000; i++) sum += new Node2(10).child.child.depth;

// Retained instances across GC churn keep identity and fields.
const retained = [];
for (let i = 0; i < 20000; i++) {
  const p = new Point(i, -i);
  if (i % 100 === 0) retained.push(p);
  if (i % 1000 === 0) { let junk = []; for (let j = 0; j < 1000; j++) junk.push({ j, s: "x" + j }); sum += junk.length; }
}
for (let i = 0; i < retained.length; i++) {
  check(retained[i].x === i * 100 && retained[i].y === -i * 100, "retained");
  check(retained[i] instanceof Point, "retained proto");
}

// Getter on prototype, setter during construction.
class WithGetter { constructor() { this._v = 5; } get v() { return this._v * 2; } }
for (let i = 0; i < 5000; i++) sum += new WithGetter().v;

// Many arguments (> 8) miss to the helper.
class Many { constructor(a,b,c,d,e,f,g,h,i2,j) { this.t = a+b+c+d+e+f+g+h+i2+j; } }
for (let i = 0; i < 2000; i++) sum += new Many(1,2,3,4,5,6,7,8,9,10).t;

console.log("ok", sum);
