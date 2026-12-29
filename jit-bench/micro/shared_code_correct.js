// Operations whose code is shared by all functions, with the operands that take each path.
function eq(a, b, what) { if (!Object.is(a, b)) throw Error(what + ": " + String(a) + " not " + String(b)); }
const R = 60;

// Reads and stores: own, external, inherited, new, accessor, and more shapes than a site keeps.
function get(o) { return o.p; }
function put(o, v) { o.p = v; return o.p; }
function make(a, b) { const o = {}; o.p = a; o.q = b; return o; }
function many(o, v) { o.a1 = v; o.a2 = v; o.a3 = v; o.a4 = v; o.a5 = v; o.a6 = v; o.a7 = v; o.a8 = v; o.a9 = v; o.a10 = v; return o.a1 + o.a10; }
class Base { get p() { return this.hidden; } set p(v) { this.hidden = v + 1; } }
class Derived extends Base { constructor() { super(); this.hidden = 1; } }
function shapes(k) { const o = {}; for (let i = 0; i < k; i++) o["x" + i] = i; o.p = k; return o; }
Number.prototype.p = "number"; Boolean.prototype.p = "boolean"; String.prototype.p = "string";
for (let r = 0; r < R; r++) {
  const inherited = Object.create({ p: r });
  eq(get(inherited), r, "inherited"); inherited.p = -r; eq(get(inherited), -r, "own hides inherited");
  eq(get(r), "number", "number"); eq(get(r + 0.5), "number", "double"); eq(get(true), "boolean", "boolean"); eq(get("s"), "string", "string");
  eq(put(new Derived(), r), r + 1, "setter");
  for (let k = 0; k < 12; k++) { eq(get(shapes(k)), k, "shape"); eq(put(shapes(k), r), r, "store"); }
  const m = make(r, r + 1); eq(m.p + m.q, 2 * r + 1, "new properties"); eq(many({}, r), 2 * r, "external properties");
  const frozen = Object.freeze({ p: 1 }); eq(put(frozen, 5), 1, "frozen");
  let error = 0; for (const bad of [null, undefined]) { try { get(bad); } catch (e) { error++; } try { put(bad, 1); } catch (e) { error++; } } eq(error, 4, "nullish");
}
// A setter that appears on a prototype after the store that adds the property was compiled.
function Point(x) { this.late = x; }
for (let r = 0; r < R; r++) eq(new Point(r).late, r, "before setter");
Object.defineProperty(Point.prototype, "late", { set(v) { this.other = v; }, get() { return "setter"; }, configurable: true });
for (let r = 0; r < R; r++) { const q = new Point(r); eq(q.late, "setter", "after setter"); eq(q.other, r, "setter value"); }

function length(x) { return x.length; }
const holes = []; holes[100000] = 1;
for (let r = 0; r < R; r++) { eq(length("ab" + r), 2 + String(r).length, "string"); eq(length([1, 2, 3]), 3, "array"); eq(length(holes), 100001, "sparse"); eq(length({ length: r }), r, "object"); eq(length(new Uint8Array(r)), r, "typed"); eq(length(eq), 3, "function"); }

function add(a, b) { return a + b; }
function add3(a, b, c) { return a + b + c; }
const adds = [["", "", ""], ["a", "", "a"], ["a", 0, "a0"], [-2147483648, "x", "-2147483648x"], ["x", -2147483648, "x-2147483648"], [2147483647, "", "2147483647"],
  ["x".repeat(16), "y".repeat(16), "x".repeat(16) + "y".repeat(16)], ["x".repeat(17), "y".repeat(16), "x".repeat(17) + "y".repeat(16)], ["é", "a", "éa"], ["漢", 1, "漢1"], ["a", 1.5, "a1.5"],
  ["a", null, "anull"], [undefined, "a", "undefineda"], [true, "a", "truea"], ["a", {}, "a[object Object]"], [[1, 2], "a", "1,2a"], [1, 2, 3], [0.1, 0.2, 0.1 + 0.2], [2147483647, 1, 2147483648], [NaN, 1, NaN], [-0, -0, -0], [1n, 2n, 3n], ["a", 1n, "a1"], [true, 1, 2], [null, 1, 1]];
for (let r = 0; r < R; r++) for (const [a, b, want] of adds) { eq(add(a, b), want, "add"); eq(add3("", a, b), "" + a + b, "add3"); }
let threw = 0; for (let r = 0; r < R; r++) { try { add("a", Symbol()); } catch (e) { threw += e instanceof TypeError; } } eq(threw, R, "symbol");

const numbers = [0, -0, 1, -1, 0.5, -1.5, 2147483647, -2147483648, 4294967296, NaN, Infinity, "2", "x", true, null, undefined, { valueOf() { return 7; } }];
const slow = [(a, b) => Number(a) - Number(b), (a, b) => Number(a) * Number(b)];
function sub(a, b) { return a - b; } function mul(a, b) { return a * b; } function div(a, b) { return a / b; }
function lt(a, b) { return a < b; } function le(a, b) { return a <= b; } function gt(a, b) { return a > b; } function ge(a, b) { return a >= b; }
function same(a, b) { return a === b; } function differ(a, b) { return a !== b; }
function not(a) { return !a; } function branch(a) { return a ? 1 : 0; }
for (let r = 0; r < R; r++) for (const a of numbers) {
  eq(not(a), !Boolean(a), "not"); eq(branch(a), Number(Boolean(a)), "branch");
  for (const b of numbers) {
    eq(sub(a, b), slow[0](a, b), "sub"); eq(mul(a, b), slow[1](a, b), "mul"); eq(div(a, b), Number(a) / Number(b), "div");
    const strings = typeof a === "string" && typeof b === "string", x = strings ? a : Number(a), y = strings ? b : Number(b);
    eq(lt(a, b), x < y, "<"); eq(le(a, b), x <= y, "<="); eq(gt(a, b), x > y, ">"); eq(ge(a, b), x >= y, ">=");
    const identical = Object.is(a, b) && a === a || a === 0 && b === 0; eq(same(a, b), identical, "==="); eq(differ(a, b), !identical, "!==");
  }
}
eq(branch(""), 0, "empty"); eq(branch(0n), 0, "0n"); eq(not(1n), false, "1n");

// Builtins at a site that also calls something else.
function code(s, i) { return s.charCodeAt(i); } function at(s, i) { return s.charAt(i); }
function push(a, x) { return a.push(x); } function pop(a) { return a.pop(); }
function abs(x) { return Math.abs(x); } function floor(x) { return Math.floor(x); } function ceil(x) { return Math.ceil(x); } function trunc(x) { return Math.trunc(x); }
function parse(f, x) { return f(x); }
const long = "0123456789".repeat(20) + "é漢", part = long.slice(3, 190);
for (let r = 0; r < R; r++) {
  eq(code(long, 200), 233, "code"); eq(code(long, 201), 0x6f22, "wide code"); eq(code(part, 4), 55, "slice"); eq(code(long, 500), NaN, "out of range"); eq(code(long, -1), NaN, "negative"); eq(code({ charCodeAt() { return "own"; } }, 1), "own", "other method");
  eq(at(long, 201), "漢", "at"); eq(at(long, 5), "5", "at"); eq(at(part, 0), "3", "at slice"); eq(at(long, 999), "", "at end");
  const a = []; eq(pop(a), undefined, "pop empty"); eq(push(a, 1), 1, "push"); eq(push(a, 1.5), 2, "push"); eq(push(a, "s"), 3, "push"); eq(pop(a), "s", "pop"); eq(pop(a), 1.5, "pop"); eq(a.length, 1, "left");
  const f = Object.freeze([1]); let e = 0; try { push(f, 2); } catch { e++; } try { pop(f); } catch { e++; } eq(e, 2, "frozen array");
  for (const x of [0, -0, 1, -1, -2147483648, 1.5, -1.5, -0.5, 0.5, 3e9, -3e9, NaN, Infinity]) { eq(abs(x), x < 0 || Object.is(x, -0) ? -x : x, "abs"); eq(trunc(x), x < 0 || Object.is(x, -0) ? ceil(x) : floor(x), "trunc"); eq(floor(x) <= x || x !== x, true, "floor"); }
  eq(parse(parseInt, "12px"), 12, "parseInt"); eq(parse(Number, "1.5"), 1.5, "Number"); eq(parse((x) => x + r, 1), 1 + r, "function");
}
console.log("shared_code_correct OK");
