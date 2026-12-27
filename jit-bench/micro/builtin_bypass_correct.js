// Calls that skip the frame of a builtin, and bind without property protocol.
let fails = 0;
function eq(got, want, name) {
  got = JSON.stringify(got); want = JSON.stringify(want);
  if (got !== want && fails++ < 20) console.log("FAIL", name, got, want);
}
const N = 400;
// A proxy target sees HasOwnProperty and Get for length, and Get for name.
const log = [];
const proxy = new Proxy(function f(a, b) {}, {
  getOwnPropertyDescriptor(t, k) { log.push("own " + String(k)); return Reflect.getOwnPropertyDescriptor(t, k); },
  get(t, k, r) { log.push("get " + String(k)); return k === "name" ? "seen" : k === "length" ? 7 : Reflect.get(t, k, r); },
});
const bound = Function.prototype.bind.call(proxy, null, 1);
eq(log, ["own length", "get length", "get name"], "proxy traps");
eq([bound.name, bound.length], ["bound seen", 6], "proxy result");
function plain(a, b, c) {} eq([plain.bind(0, 1).length, plain.bind().name], [2, "bound plain"], "plain bind");
Object.defineProperty(plain, "length", { get() { return 9; } }); Object.defineProperty(plain, "name", { get() { return "g"; } });
eq([plain.bind(0, 1).length, plain.bind().name], [8, "bound g"], "accessors");
delete plain.length; delete plain.name; eq([plain.bind().length, plain.bind().name], [0, "bound "], "inherited");
// charAt and charCodeAt with no argument, a missing cache entry and ropes.
for (let i = 0; i < N * 5; i++) {
  const s = "abc", w = "\u3042b", rope = "xy" + s;
  eq([i | 0, s.charAt(), s.charCodeAt(), w.charAt(), w.charCodeAt(), rope.charAt(), s.charAt(9), s.charAt(-1), s.at(-1)], [i, "a", 97, "\u3042", 0x3042, "x", "", "", "c"], "charAt");
}
// Bound calls.
function sloppy() { return typeof this; } function strict() { "use strict"; return typeof this; }
for (let i = 0; i < N; i++) {
  eq([sloppy.bind(5)(), strict.bind(5)(), Math.max.bind(null)(1, 9), sloppy.bind(1).bind(2)(), strict.bind(1, 2)()], ["object", "number", 9, "object", "number"], "bound");
}
// A bound class still needs new.
class C { constructor() { this.v = new.target.name; } } class D extends C {}
for (let i = 0; i < N; i++) for (const B of [C.bind(null), D.bind(), C.bind(null, 1)]) {
  let e; try { B(); } catch (error) { e = error; } eq(e instanceof TypeError, true, "bound class"); eq(typeof new B().v, "string", "bound class");
}
// exec coerces lastIndex once, and constant array literals are fresh.
for (let i = 0; i < N; i++) {
  let n = 0; const re = /a/g; re.lastIndex = { valueOf() { n++; return 1; } }; eq([re.exec("aaa").index, n, re.lastIndex], [1, 1, 2], "lastIndex");
  const t = (() => [1, "a", null, true, 2.5, "b", "c", 9])(); t[0] += i; t.push(i); eq(t, [1 + i, "a", null, true, 2.5, "b", "c", 9, i], "template");
}
if (typeof $262 !== "undefined") {
  const other = $262.createRealm().global, exec = other.RegExp.prototype.exec;
  const re = /a(b)/; re.x = exec; const bad = /a/g; Object.defineProperty(bad, "lastIndex", { value: 0, writable: false }); bad.x = exec;
  for (let i = 0; i < N; i++) {
    eq(Object.getPrototypeOf(re.x("ab")) === other.Array.prototype, true, "realm of result");
    let e; try { bad.x("a"); } catch (error) { e = error; } eq(e.constructor === other.TypeError, true, "realm of error");
  }
}
if (fails) throw Error("builtin_bypass_correct: " + fails + " failures");
console.log("builtin_bypass_correct OK");
