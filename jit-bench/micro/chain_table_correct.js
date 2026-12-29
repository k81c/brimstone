// Calls between compiled functions that stay in native code: many callees at one
// site, collections and exits below callers, receivers, and code that is evicted.
function eq(a, b, what) { if (!Object.is(a, b)) throw Error(what + ": " + String(a) + " not " + String(b)); }
const fns = [];
for (let k = 0; k < 300; k++) {
  fns.push(new Function("x", "y", `let s = ${k}; for (let i = 0; i < 4; i++) s += x; return y === undefined ? s : s - y;`));
}
function callAll(x) { let s = 0; for (let i = 0; i < fns.length; i++) s += fns[i](x) + fns[i](x, 1); return s; }
for (let r = 0; r < 150; r++) eq(callAll(r), 2 * (44850 + 1200 * r) - 300, "many callees");

function sloppy() { let t = this; for (let i = 0; i < 3; i++) t = this; return t; }
function strict() { "use strict"; let t = this; for (let i = 0; i < 3; i++) t = this; return t; }
const holder = { sloppy, strict };
function receivers() {
  eq(sloppy(), globalThis, "sloppy receiver"); eq(strict(), undefined, "strict receiver");
  eq(holder.sloppy(), holder, "sloppy method"); eq(holder.strict(), holder, "strict method");
  eq(typeof sloppy.call(5), "object", "sloppy primitive"); eq(strict.call(5), 5, "strict primitive");
}
for (let r = 0; r < 400; r++) receivers();

function leaf(o, k) { let s = ""; for (let i = 0; i < 3; i++) s += o[k]; return s; }
function mid(o, k, d) { const kept = { d }; const r = d > 0 ? mid(o, k, d - 1) : leaf(o, k); eq(kept.d, d, "frame"); return r; }
for (let r = 0; r < 300; r++) {
  eq(mid({ a: r }, "a", r % 20), "" + r + r + r, "value");
  eq(mid(["p", "q"], 1, r % 20), "qqq", "other type");
  let caught = null;
  try { mid(null, "a", r % 20); } catch (e) { caught = e; }
  eq(caught instanceof TypeError, true, "throw through callers");
}

function deep(n) { return n === 0 ? 0 : 1 + deep(n - 1); }
for (let r = 0; r < 20; r++) eq(deep(3000), 3000, "deeper than the native limit");

// Every comparison that is done without a helper, and one that is not.
function loose(a, b) { let r = 0; for (let i = 0; i < 2; i++) r = a == b ? 1 : 0; return a != b ? r : r + 1; }
const o = {}, p = { valueOf() { return 3; } };
const cases = [[null, undefined, 2], [null, 0, 0], [undefined, false, 0], [1, 1, 2], [1, 1.5, 0], [NaN, NaN, 0], [0, -0, 2],
  [o, o, 2], [o, p, 0], ["ab", "a" + String.fromCharCode(98), 2], ["a", "b", 0], [p, 3, 2], ["3", 3, 2], [true, 1, 2], [o, null, 0]];
for (let r = 0; r < 300; r++) for (const [a, b, want] of cases) { eq(loose(a, b), want, "==" ); eq(loose(b, a), want, "=="); }

// A class made for each call: the shape at a site is new every time.
function fresh(n) { function P() { this.a = 4; } P.prototype.b = 6; const v = new P(); let s = 0; for (let i = 0; i < n; i++) s += v.a + v.b; return s; }
for (let r = 0; r < 100; r++) eq(fresh(r), 10 * r, "new shape");
console.log("chain_table_correct OK");
