/*---
description: >
  Closure length/name/prototype are materialized lazily, with descriptors,
  key order, delete/redefine, and integrity-level semantics unchanged.
---*/

// Descriptors and own-key order are as if defined at creation.
const f = (a, b, c) => a;
assert.sameValue(f.length, 3);
assert.sameValue(f.name, "f");
assert.compareArray(Object.getOwnPropertyNames(f), ["length", "name"]);
const lengthDesc = Object.getOwnPropertyDescriptor(f, "length");
assert.sameValue(lengthDesc.value, 3);
assert.sameValue(lengthDesc.writable, false);
assert.sameValue(lengthDesc.enumerable, false);
assert.sameValue(lengthDesc.configurable, true);
const nameDesc = Object.getOwnPropertyDescriptor(f, "name");
assert.sameValue(nameDesc.value, "f");
assert.sameValue(nameDesc.writable, false);
assert.sameValue(nameDesc.configurable, true);
assert.compareArray(Object.keys(f), []);

// Adding a user property before touching length/name keeps creation order.
const g = (a) => a;
g.x = 1;
g[0] = "zero";
assert.compareArray(Object.getOwnPropertyNames(g), ["0", "length", "name", "x"]);
assert.sameValue(g.length, 1);
assert.sameValue(g.name, "g");

// Delete and redefine (configurable, non-writable).
const d = (a) => a;
assert.sameValue(delete d.length, true);
assert.sameValue(d.length, 0); // Function.prototype.length
assert.compareArray(Object.getOwnPropertyNames(d), ["name"]);
Object.defineProperty(d, "name", { value: "renamed" });
assert.sameValue(d.name, "renamed");
Object.defineProperty(d, "length", {
  value: 42,
  writable: true,
  enumerable: true,
  configurable: true,
});
assert.sameValue(d.length, 42);
assert.compareArray(Object.keys(d), ["length"]);

// Integrity levels before touching length/name.
const frozen = (a) => a;
Object.freeze(frozen);
assert.sameValue(Object.isFrozen(frozen), true);
assert.sameValue(frozen.length, 1);
assert.sameValue(frozen.name, "frozen");
const prevented = (a, b) => a;
Object.preventExtensions(prevented);
assert.sameValue(Object.isExtensible(prevented), false);
assert.sameValue(prevented.length, 2);
const sealed = (a) => a;
Object.seal(sealed);
assert.sameValue(Object.isSealed(sealed), true);
assert.sameValue(sealed.length, 1);

// Constructor prototype identity and descriptor; construct before touching it.
function C(x) {
  this.x = x;
}
let sum = 0;
for (let i = 0; i < 10; i++) sum += new C(i).x;
assert.sameValue(sum, 45);
const proto = C.prototype;
assert.sameValue(proto.constructor, C);
assert.sameValue(C.prototype, proto);
const protoDesc = Object.getOwnPropertyDescriptor(C, "prototype");
assert.sameValue(protoDesc.writable, true);
assert.sameValue(protoDesc.enumerable, false);
assert.sameValue(protoDesc.configurable, false);
assert.sameValue(new C(5) instanceof C, true);

// Generator/async/async-generator shapes.
function* gen(a) {
  yield a;
}
assert.compareArray(Object.getOwnPropertyNames(gen), ["length", "name", "prototype"]);
assert.sameValue(gen(4).next().value, 4);
async function af(a, b) {
  return a;
}
assert.compareArray(Object.getOwnPropertyNames(af), ["length", "name"]);
async function* ag(a) {
  yield a;
}
assert.compareArray(Object.getOwnPropertyNames(ag), ["length", "name", "prototype"]);

// Class constructor, methods, static private state.
class K {
  constructor(x) {
    this.x = x;
  }
  m() {
    return this.x;
  }
  static #sp = 11;
  static getSp() {
    return K.#sp;
  }
}
assert.sameValue(K.length, 1);
assert.sameValue(new K(3).m(), 3);
assert.sameValue(K.getSp(), 11);
class Sub extends K {}
assert.sameValue(new Sub(2).m(), 2);

// Computed-name inference, bound functions, prototype-chain reads.
const obj = { ["comp" + 1]: (a) => a };
assert.sameValue(obj.comp1.name, "comp1");
function bf(a, b, c) {
  return a;
}
const bound = bf.bind(null, 1);
assert.sameValue(bound.length, 2);
assert.sameValue(bound.name, "bound bf");
assert.sameValue(Object.create(f).length, 3);

// Many properties (map mode) still see length/name.
const mp = (a, b) => a;
for (let i = 0; i < 80; i++) mp["p" + i] = i;
assert.sameValue(mp.length, 2);
assert.sameValue(mp.name, "mp");
assert.sameValue(mp.p79, 79);

// Builtin length/name.
assert.sameValue(Math.max.length, 2);
assert.sameValue(Math.max.name, "max");
assert.sameValue(Array.prototype.push.length, 1);

// Repeated prototype assignment on fresh constructors at one store site:
// the store cache must not key on the pre-materialization lazy shape.
let protoOk = 0;
for (let i = 0; i < 100; i++) {
  function F() {
    this.x = i;
  }
  F.prototype = { y: i + 1 };
  const o = new F();
  if (o.x === i && o.y === i + 1 && F.prototype.y === i + 1) protoOk++;
}
assert.sameValue(protoOk, 100);
