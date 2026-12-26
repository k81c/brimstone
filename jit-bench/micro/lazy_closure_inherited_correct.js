// Inherited properties read from closures whose own length, name and prototype
// have not been created yet.
let fails = 0;
function eq(got, want, name) {
  if (!Object.is(got, want) && fails++ < 20) console.log("FAIL", name, String(got), String(want));
}
const make = i => function named(a, b) { return i; };
const readCall = f => f.call, readLength = f => f.length, readName = f => f.name;
const readProto = f => f.prototype, readMissing = f => f.missing, readShared = f => f.shared;
const call = Function.prototype.call;
for (let i = 0; i < 2000; i++) {
  const f = make(i);
  eq(readCall(f), call, "inherited"); eq(readMissing(f), undefined, "missing");
  eq(readLength(f), 2, "length"); eq(readName(f), "named", "name");
  eq(readProto(f).constructor, f, "prototype"); eq(readCall(f), call, "after prototype");
}
for (let i = 0; i < 2000; i++) {
  const f = make(i); f.call = i; eq(readCall(f), i, "own after define"); f.missing = i; eq(readMissing(f), i, "missing defined");
  const g = make(i); eq(readCall(g), call, "fresh closure"); eq(readMissing(g), undefined, "fresh missing");
}
Function.prototype.shared = 1;
for (let i = 0; i < 1000; i++) eq(readShared(make(i)), 1, "shared");
Function.prototype.shared = 2; eq(readShared(make(0)), 2, "shared changed");
for (let i = 0; i < 1000; i++) eq(readShared(make(i)), 2, "shared changed");
delete Function.prototype.shared; eq(readShared(make(0)), undefined, "shared deleted");
for (let i = 0; i < 1000; i++) eq(readShared(make(i)), undefined, "shared deleted");
Object.prototype.shared = 3; eq(readShared(make(0)), 3, "deeper prototype");
for (let i = 0; i < 1000; i++) eq(readShared(make(i)), 3, "deeper prototype");
Function.prototype.shared = 4; eq(readShared(make(0)), 4, "nearer prototype"); delete Function.prototype.shared; delete Object.prototype.shared;
const f = make(1); eq(readCall(f), call, "before setPrototypeOf");
Object.setPrototypeOf(f, { call: "other" }); for (let i = 0; i < 500; i++) { eq(readCall(f), "other", "after setPrototypeOf"); eq(readCall(make(1)), call, "others keep"); }
Function.prototype.length2 = 5; for (let i = 0; i < 500; i++) eq(make(i).length2, 5, "new name"); delete Function.prototype.length2;
class A { static s() { return 1; } } class B extends A {}
for (let i = 0; i < 1000; i++) { eq(B.s, A.s, "static inherited"); eq(readCall(B), call, "class call"); }
A.s = 9; eq(B.s, 9, "static replaced");
if (fails) throw Error("lazy_closure_inherited_correct: " + fails + " failures");
console.log("lazy_closure_inherited_correct OK");
