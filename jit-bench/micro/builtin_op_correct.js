// Compares hot builtin calls with the same calls through Reflect.apply, which
// always runs the generic builtin.
const nums = [0, -0, 1, -1, 7, 255, 65.9, -0.5, 0.5, 1.5, 2.5, -1.5, -2.5, 0.49999999999999994,
  2147483647, -2147483648, 2147483648, 4294967295, 4294967296.5, 4503599627370497.5, 1e300, -1e300,
  Infinity, -Infinity, NaN, 1e-320];
const coerced = ["3", "", null, undefined, true, { valueOf() { return 5; } }, [2]];
const throwing = [1n, Symbol("s"), { valueOf() { throw new RangeError("v"); } }];
const rope = (() => { let r = "ab"; for (let i = 0; i < 40; i++) r += "cd" + (i & 1); return r; });
const texts = ["", "a", "abcabc", "the quick brown fox", "ab\u00e9ab\u00e9", "\u3042\u3044,\u3042\u3044", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab", "\u{1F600}x"];
const patterns = ["", "a", "abc", "fox", "\u00e9", "\u3044", ",", "aab", "zz", "\ude00", "undefined"];
const index = [undefined, 0, 1, 3, -1, -4, 100, -100, 1.5, NaN, "2", null, Infinity, { valueOf() { return 1; } }];
let fails = 0;
function show(v) { return Object.is(v, -0) ? "-0" : Array.isArray(v) ? "[" + v.map(show) + "]" : typeof v + ":" + String(v); }
function outcome(f) { try { return show(f()); } catch (e) { return "throw " + e.constructor.name + e.message; } }
// One compiled call site per method and argument count.
function site(argc, name) {
  const args = ["a", "b", "c"].slice(0, argc).join();
  return new Function("r", "list", "out", `for (let i = 0; i < list.length; i++) {
    const [r, a, b, c] = list[i]; let v;
    try { v = r.${name}(${args}); } catch (e) { v = e; out(i, null, e); continue; }
    out(i, v, null);
  }`);
}
function check(name, method, argc, list) {
  const run = site(argc, name);
  const want = list.map(([r, ...a]) => outcome(() => Reflect.apply(method, r, a.slice(0, argc))));
  for (let round = 0; round < 3; round++) {
    run(null, list, (i, v, e) => {
      const got = e === null ? show(v) : "throw " + e.constructor.name + e.message;
      if (got !== want[i] && fails++ < 20) console.log("FAIL", name, argc, i, list[i].map(x => outcome(() => x)), got, want[i]);
    });
  }
}
const cross = (rs, as, bs = [undefined]) => rs.flatMap(r => as.flatMap(a => bs.map(b => [r, a, b])));
const args1 = [...nums, ...coerced, ...throwing];
for (const name of ["sqrt", "round", "sign", "clz32", "max", "min"]) check(name, Math[name], 1, cross([Math], args1));
for (const name of ["max", "min", "imul"]) check(name, Math[name], 2, cross([Math], args1, args1));
check("max", Math.max, 0, [[Math]]); check("max", Math.max, 3, [[Math, 1, 5, 3], [Math, NaN, 1, 2]]);
check("fromCharCode", String.fromCharCode, 1, cross([String], [...args1, 0x3042, 256, 255, 65536 + 66]));
check("fromCharCode", String.fromCharCode, 2, [[String, 65, 66]]);
const receivers = [...texts, rope(), new String("abc")];
for (const name of ["indexOf", "includes", "startsWith", "endsWith"]) {
  const search = [...patterns, rope(), undefined, 1, /a/, null];
  check(name, String.prototype[name], 1, cross(receivers, search));
  check(name, String.prototype[name], 2, cross(receivers, search, index));
}
for (const name of ["slice", "substring"]) for (const argc of [0, 1, 2]) check(name, String.prototype[name], argc, cross(receivers, index, index));
check("charAt", String.prototype.charAt, 0, receivers.map(r => [r]));
check("charAt", String.prototype.charAt, 1, cross(receivers, index));
const obj = {}, sym = Symbol("t");
const arrays = () => [[], [1, 2, 3, 2], [0, -0, NaN, 1.5, 2147483648], [NaN], ["a", "ab", "\u3042", rope()], [obj, null, undefined, true, sym, 5n], [1, , 3], [, ,],
  Object.assign([1, 2], { x: 1 }), Object.freeze([1, 2, 3]), new Uint8Array([1, 2, 3]), { length: 2, 0: 1, 1: 2 }];
const needles = [1, 2, 0, -0, NaN, 1.5, 2147483648, "a", "\u3042", rope(), obj, null, undefined, true, sym, 5n, {}, "zz"];
for (const name of ["indexOf", "includes"]) for (const argc of [1, 2]) check(name, Array.prototype[name], argc, cross(arrays().slice(0, 11), needles, index));
for (const argc of [0, 1, 2]) check("slice", Array.prototype.slice, argc, cross(arrays().slice(0, 10), index, index));
check("isArray", Array.isArray, 1, cross([Array], [[], {}, 1, "a", null, undefined, new Proxy([], {}), new Proxy({}, {}), (() => { const p = Proxy.revocable([], {}); p.revoke(); return p.proxy; })(), Object.create([]), new Uint8Array(1)]));

// Behavior that depends on state outside the arguments.
function expect(cond, name) { if (!cond && fails++ < 20) console.log("FAIL", name); }
for (let i = 0; i < 3000; i++) {
  const r = Math.random(); expect(r >= 0 && r < 1, "random");
  const a = [i, i + 1, i + 2], s = a.slice(1);
  s[0] = -1; s.push(9);
  expect(a[1] === i + 1 && a.length === 3 && s.length === 3 && s[2] === 9, "slice is a copy");
}
class Sub extends Array {}
const sub = Sub.from([1, 2, 3]);
for (let i = 0; i < 300; i++) expect(sub.slice(1) instanceof Sub, "subclass species");
const plain = [1, 2, 3];
function sliceOf(a) { return a.slice(0, 2); }
for (let i = 0; i < 300; i++) sliceOf(plain);
plain.constructor = { [Symbol.species]: Sub };
expect(sliceOf(plain) instanceof Sub, "own constructor");
const species = Object.getOwnPropertyDescriptor(Array, Symbol.species);
Object.defineProperty(Array, Symbol.species, { get() { return Sub; }, configurable: true });
for (let i = 0; i < 100; i++) expect(sliceOf([1, 2]) instanceof Sub, "species getter");
Object.defineProperty(Array, Symbol.species, species);
expect(!(sliceOf([1, 2]) instanceof Sub), "species restored");
const holey = [1, , 3];
function has(a, v) { return a.indexOf(v) + "," + a.includes(v); }
for (let i = 0; i < 300; i++) expect(has(holey, 7) === "-1,false", "hole");
Array.prototype[1] = 7; expect(has(holey, 7) === "1,true", "hole on prototype"); delete Array.prototype[1];
function root(v) { return Math.sqrt(v); }
for (let i = 0; i < 300; i++) expect(root(9) === 3, "sqrt");
const sqrt = Math.sqrt; Math.sqrt = () => "patched"; expect(root(9) === "patched", "override"); Math.sqrt = sqrt; expect(root(9) === 3, "restore");
// Collections during allocating operations.
let text = ""; for (let i = 0; i < 3000; i++) text += String.fromCharCode(97 + i % 26);
text.charCodeAt(0);
let sum = 0;
const parts = [{ x: 1, p: "BAD" }, { q: "BAD", x: 2 }];
for (let i = 0; i < 6000; i++) {
  const piece = text.slice(i % 1000, 2000 + i % 900);
  sum += piece.length + parts[i & 1].x + [i, piece, i].slice(1).length;
  if ((i & 63) === 0) parts.reverse();
}
expect(sum === (() => { let t = 0; for (let i = 0; i < 6000; i++) t += 2000 + i % 900 - i % 1000 + 2; return t; })() + 9000, "gc " + sum);
if (fails) throw Error("builtin_op_correct: " + fails + " failures");
console.log("builtin_op_correct OK");
