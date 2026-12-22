// for-in enumeration cache correctness: order, shadowing, deletion/addition
// during iteration, proto mutation between iterations, map-mode/proxy bail,
// arrays (length shadowing, holes, sparse), symbols, non-enumerable.
function keys(o) { const r = []; for (const k in o) r.push(k); return r.join(","); }
function eq(name, got, want) {
  if (got !== want) throw new Error(name + ": got [" + got + "] want [" + want + "]");
}

// Basic order: indices ascending, then named insertion order, then proto.
eq("basic", keys({b:1, 2:1, a:1, 0:1, 10:1, 1:1}), "0,1,2,10,b,a");
const proto = {p:1, q:2, 5:"five", 1:"one"};
const child = Object.create(proto); child.a = 1; child[3] = 3; child[1] = "own1";
eq("proto", keys(child), "1,3,a,5,p,q");
// Non-enumerable shadows proto enumerable.
const p2 = {x:1, y:2};
const c2 = Object.create(p2);
Object.defineProperty(c2, "x", {value: 9, enumerable: false});
eq("shadowNonEnum", keys(c2), "y");
// Symbol keys ignored, private-ish names fine.
const sym = Symbol("s");
const so = {a:1}; so[sym] = 2; so.b = 3;
eq("symbol", keys(so), "a,b");
// Array: length non-enumerable shadows proto length; holes skipped.
const arr = [10, , 30]; arr.extra = 1;
eq("array", keys(arr), "0,2,extra");
const arrProto = {length: "L", z: 1};
const arr2 = [1,2]; Object.setPrototypeOf(arr2, arrProto);
eq("arrayLengthShadow", keys(arr2), "0,1,z");
// Sparse array.
const sparse = []; sparse[100000] = 1; sparse[5] = 2; sparse.name = 3;
eq("sparse", keys(sparse), "5,100000,name");
// Non-enumerable index (sparse) shadows proto index.
const sp = []; Object.defineProperty(sp, "7", {value: 1, enumerable: false});
Object.setPrototypeOf(sp, {7: "proto7", w: 1});
eq("sparseShadow", keys(sp), "w");
// Deletion during iteration: own named, proto named, indexed.
{
  const o = {a:1,b:2,c:3,d:4}; const seen = [];
  for (const k in o) { seen.push(k); if (k === "a") delete o.c; }
  eq("deleteOwn", seen.join(","), "a,b,d");
}
{
  const p = {p1:1,p2:2,p3:3}; const o = Object.create(p); o.a = 1;
  const seen = [];
  for (const k in o) { seen.push(k); if (k === "a") delete p.p2; }
  eq("deleteProto", seen.join(","), "a,p1,p3");
}
{
  const o = [1,2,3,4]; const seen = [];
  for (const k in o) { seen.push(k); if (k === "0") delete o[2]; }
  eq("deleteIndex", seen.join(","), "0,1,3");
}
// Addition during iteration must not crash; added own key may or may not appear,
// but original keys all appear exactly once.
{
  const o = {a:1,b:2}; const seen = [];
  for (const k in o) { seen.push(k); if (k === "a") o.c = 3; }
  if (!seen.includes("a") || !seen.includes("b")) throw new Error("addDuring " + seen);
}
// Proto mutation between iterations is observed (epoch invalidation).
{
  const p = {p1:1}; const o = Object.create(p); o.a = 1;
  eq("protoBefore", keys(o), "a,p1");
  p.p2 = 2;
  eq("protoAfterAdd", keys(o), "a,p1,p2");
  Object.defineProperty(p, "p1", {enumerable: false});
  eq("protoAfterNonEnum", keys(o), "a,p2");
  delete p.p2;
  eq("protoAfterDelete", keys(o), "a");
}
// Own mutation between iterations (same object, shape transitions).
{
  const o = {a:1};
  eq("own1", keys(o), "a");
  o.b = 2;
  eq("own2", keys(o), "a,b");
  delete o.a; // map mode now
  eq("own3", keys(o), "b");
  o.c = 3;
  eq("own4", keys(o), "b,c");
}
// setPrototypeOf between iterations.
{
  const o = {a:1};
  eq("sp1", keys(o), "a");
  Object.setPrototypeOf(o, {z:9});
  eq("sp2", keys(o), "a,z");
  Object.setPrototypeOf(o, null);
  eq("sp3", keys(o), "a");
}
// Null-proto object.
eq("nullProto", keys(Object.assign(Object.create(null), {a:1, 1:2})), "1,a");
// Proxy in chain / as receiver: legacy path, traps observed.
{
  let traps = 0;
  const px = new Proxy({a:1,b:2}, {
    ownKeys(t) { traps++; return Reflect.ownKeys(t); },
    getOwnPropertyDescriptor(t, k) { return Reflect.getOwnPropertyDescriptor(t, k); },
  });
  eq("proxy", keys(px), "a,b");
  if (traps === 0) throw new Error("proxy trap not called");
  const o = Object.create(px); o.c = 3;
  eq("proxyProto", keys(o), "c,a,b");
}
// Map-mode object (many props / deletions).
{
  const o = {};
  for (let i = 0; i < 80; i++) o["k" + i] = i;
  delete o.k0; delete o.k79;
  const ks = keys(o).split(",");
  if (ks.length !== 78 || ks[0] !== "k1" || ks[77] !== "k78") throw new Error("mapMode " + ks);
}
// Class instance + prototype methods non-enumerable.
{
  class C { constructor() { this.x = 1; this.y = 2; } m() {} }
  C.prototype.extra = 5;
  eq("class", keys(new C()), "x,y,extra");
}
// Getter enumerable, accessor on proto.
{
  const p = {}; Object.defineProperty(p, "g", {get() { return 1; }, enumerable: true});
  const o = Object.create(p); o.a = 1;
  eq("getter", keys(o), "a,g");
}
// Frozen / sealed.
eq("frozen", keys(Object.freeze({a:1,b:2})), "a,b");
eq("sealed", keys(Object.seal({a:1})), "a");
// Empty, only non-enumerable, only symbols.
eq("empty", keys({}), "");
eq("onlyNonEnum", keys(Object.defineProperty({}, "a", {value:1})), "");
// Repeated iteration over many same-shape objects + GC churn.
{
  let s = 0;
  for (let i = 0; i < 5000; i++) {
    const o = {a:i, b:2, c:3};
    for (const k in o) s += o[k];
    const junk = {x: [i, i+1], y: "s" + i};
    if (junk.x[0] !== i) throw new Error("junk");
  }
  if (s !== 5000 * 5 + (4999 * 5000) / 2) throw new Error("churn " + s);
}
// Nested for-in over same object.
{
  const o = {a:1,b:2}; let n = 0;
  for (const k1 in o) for (const k2 in o) n++;
  if (n !== 4) throw new Error("nested " + n);
}
// for-in over primitives via wrapper paths in caller (object coercion done by VM):
// string object is exotic (legacy), function exotic, typed array exotic.
eq("stringObj", keys(new String("ab")), "0,1");
function fn() {} fn.custom = 1;
eq("function", keys(fn), "custom");
eq("typedArray", keys(new Uint8Array([5,6])), "0,1");
console.log("forin_enum_correct ok");
