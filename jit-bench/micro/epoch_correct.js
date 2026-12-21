// Epoch prelude correctness: proto/external/primitive/global reads
// across mutation, override, delete, shadowing and polymorphism.
function check(name, got, want) {
  if (!Object.is(got, want)) throw new Error(name + ": got " + got + " want " + want);
}
function hot(f, n) { let s = 0; for (let i = 0; i < n; i++) s += f(); return s; }

// Prototype inline read, value overwrite, shadow, delete, accessor.
function C() { this.a = 1; }
C.prototype.x = 7;
const o = new C();
check("proto", hot(() => o.x, 200000), 1400000);
C.prototype.x = 8;
check("proto overwrite", hot(() => o.x, 200000), 1600000);
o.x = 9;
check("proto shadow own", hot(() => o.x, 200000), 1800000);
delete o.x;
check("proto unshadow", hot(() => o.x, 200000), 1600000);
Object.defineProperty(C.prototype, "x", { get() { return 11; }, configurable: true });
check("proto accessor", hot(() => o.x, 200000), 2200000);
Object.defineProperty(C.prototype, "x", { value: 12, writable: true, configurable: true });
check("proto back to data", hot(() => o.x, 200000), 2400000);
delete C.prototype.x;
check("proto deleted", hot(() => o.x || 3, 200000), 600000);
C.prototype.x = 13;
check("proto re-added", hot(() => o.x, 200000), 2600000);
// Ancestor mutation: add shadow on intermediate prototype.
const mid = Object.create(C.prototype);
const leaf = Object.create(mid);
check("chain", hot(() => leaf.x, 200000), 2600000);
mid.x = 21;
check("chain shadow", hot(() => leaf.x, 200000), 4200000);
delete mid.x;
check("chain unshadow", hot(() => leaf.x, 200000), 2600000);
Object.setPrototypeOf(leaf, { x: 31 });
check("setPrototypeOf", hot(() => leaf.x, 200000), 6200000);
// Unrelated prototype mutation must not break (may refill).
const other = { y: 1 };
for (let i = 0; i < 1000; i++) { other["k" + i] = i; if (o.x !== 13) throw new Error("unrelated"); }

// Own external read.
const ext = {};
for (let j = 0; j < 20; j++) ext["p" + j] = j;
check("external", hot(() => ext.p19, 200000), 3800000);
ext.p19 = 100;
check("external overwrite", hot(() => ext.p19, 200000), 20000000);
ext.extra = 1;
check("external after add", hot(() => ext.p19, 200000), 20000000);

// Prototype external read (many props on prototype).
function D() {}
for (let j = 0; j < 20; j++) D.prototype["q" + j] = j + 1;
const d = new D();
check("proto external", hot(() => d.q19, 200000), 4000000);
D.prototype.q19 = 50;
check("proto external overwrite", hot(() => d.q19, 200000), 10000000);

// Polymorphic read site (own + proto + external shapes).
const polyObjs = [{ x: 1 }, Object.create({ x: 2 }), ext2(), { y: 0, x: 4 }];
function ext2() { const e = {}; for (let j = 0; j < 10; j++) e["p" + j] = j; e.x = 3; return e; }
let ps = 0;
for (let i = 0; i < 400000; i++) ps += polyObjs[i & 3].x;
check("poly", ps, 1000000);

// Primitive method fetch: number and bool, with override.
check("num method", hot(() => (1.5).toString().length, 200000), 600000);
const origNumToString = Number.prototype.toString;
Number.prototype.toString = function () { return "zzzzz"; };
check("num method override", hot(() => (1.5).toString().length, 200000), 1000000);
Number.prototype.toString = origNumToString;
check("num method restored", hot(() => (1.5).toString().length, 200000), 600000);
check("bool method", hot(() => true.toString().length, 200000), 800000);
check("string proto method", hot(() => "abc".toUpperCase().length, 200000), 600000);
const origUpper = String.prototype.toUpperCase;
String.prototype.toUpperCase = function () { return "wxyz"; };
check("string method override", hot(() => "abc".toUpperCase().length, 200000), 800000);
String.prototype.toUpperCase = origUpper;
check("string method restored", hot(() => "abc".toUpperCase().length, 200000), 600000);

// Global read: value store, accessor conversion, delete/recreate.
globalThis.g = 3;
check("global", hot(() => g, 200000), 600000);
g = 4;
check("global store", hot(() => g, 200000), 800000);
globalThis.g = 5;
check("globalThis store", hot(() => g, 200000), 1000000);
Object.defineProperty(globalThis, "g", { get() { return 6; }, configurable: true });
check("global accessor", hot(() => g, 200000), 1200000);
Object.defineProperty(globalThis, "g", { value: 7, writable: true, configurable: true });
check("global back to data", hot(() => g, 200000), 1400000);
delete globalThis.g;
check("global deleted", hot(() => typeof g === "undefined" ? 2 : 0, 200000), 400000);
globalThis.g = 9;
check("global recreated", hot(() => g, 200000), 1800000);

// Builtin global override through a hot call site.
check("parseFloat", hot(() => parseFloat("1.5"), 200000), 300000);
const origParseFloat = parseFloat;
globalThis.parseFloat = () => 2.5;
check("parseFloat override", hot(() => parseFloat("1.5"), 200000), 500000);
globalThis.parseFloat = origParseFloat;
check("parseFloat restored", hot(() => parseFloat("1.5"), 200000), 300000);

console.log("epoch_correct ok");
