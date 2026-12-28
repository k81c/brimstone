// Regexp literals in inlined functions see changes to RegExp.prototype.
function check(actual, expected, name) {
  if (!Object.is(actual, expected)) throw new Error(name + ": " + String(actual) + " != " + String(expected));
}
const proto = RegExp.prototype, descriptors = Object.getOwnPropertyDescriptors(proto);
const f = [
  () => "aOoO".replace(/O/g, "0"), () => "aOoO".replaceAll(/O/g, "0"), () => "aOoO".search(/O/), () => (/O/.test("aO") ? "t" : "f"), () => "aOoO".match(/O/g).length,
  () => String(/O(.)/.exec("aOo")), () => "a1b22".replace(/\d+/g, "#"), () => "a1b22".search(/\d+/), () => (/\d+/.test("a1") ? "t" : "f"),
];
const run = (g) => { let r; for (let i = 0; i < 300; i++) { try { r = g(); } catch (e) { r = e.message; } } return String(r); };
const all = () => f.map(run).join("|");
// What the interpreter does, from copies of the functions that never get warm.
const cold = () => f.map((g) => { try { return String((0, eval)("(" + g.toString() + ")")()); } catch (e) { return e.message; } }).join("|");
const normal = all(); check(normal, cold(), "before"); check(normal, "a0o0|a0o0|1|t|2|Oo,o|a#b#|1|t", "normal");
const overrides = [
  ["flags", { get() { return ""; } }], ["flags", { get() { return "gy"; } }], ["global", { get() { return false; } }], ["exec", { value() { return null; } }], ["exec", { value: undefined }],
  ["test", { value() { return true; } }], [Symbol.replace, { value() { return "R"; } }], [Symbol.search, { value() { return "S"; } }], [Symbol.match, { value() { return ["M"]; } }],
  [Symbol.replace, { value: undefined }],
];
for (const [name, change] of overrides) {
  Object.defineProperty(proto, name, { configurable: true, ...change });
  const changed = all(); check(changed, cold(), "override " + String(name));
  Object.defineProperty(proto, name, descriptors[name]); check(all(), normal, "restored " + String(name));
}
// The override happens inside a loop that is already warm.
function loop(g, n) { let s = ""; for (let i = 0; i < n; i++) { if (i === n - 50) Object.defineProperty(proto, "exec", { configurable: true, value() { return null; } }); const r = g(); if (i === 0 || i === n - 1) s += r + ","; } Object.defineProperty(proto, "exec", descriptors.exec); return s; }
for (let i = 0; i < 3; i++) { check(loop(f[0], 5000), "a0o0,aOoO,", "loop replace"); check(loop(f[3], 5000), "t,f,", "loop test"); check(loop(f[7], 5000), "1,-1,", "loop search"); }
console.log("ok");
