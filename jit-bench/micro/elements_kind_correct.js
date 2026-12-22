// Elements-kind lattice correctness: SMI -> double -> elements
// transitions, holes, -0, NaN, length, species, frozen/sealed,
// sort, iterator, fusion methods, spread/varargs, Map/Set keys.
// Run under interp, --jit, --jit-gc-stress, --jit-direct-gc-stress.
let failures = 0;
function check(name, cond) {
  if (!cond) { failures++; console.log("FAIL " + name); }
}
function eqArr(name, a, b) {
  check(name + " length", a.length === b.length);
  for (let i = 0; i < b.length; i++) {
    check(name + " has " + i, (i in a) === (i in b));
    if (i in b) check(name + " [" + i + "]", Object.is(a[i], b[i]));
  }
}

// SMI basics + transitions
let a = [1, 2, 3];
eqArr("smi", a, [1, 2, 3]);
a.push(4); a[0] = -2147483648; a[1] = 2147483647;
eqArr("smi extremes", a, [-2147483648, 2147483647, 3, 4]);
a.push(1.5); // -> double
eqArr("to double", a, [-2147483648, 2147483647, 3, 4, 1.5]);
a[2] = 2.0; a.push(-0); a.push(NaN); a.push(Infinity); a.push(-Infinity);
check("double integral", a[2] === 2 && Object.is(a[2], 2));
check("double -0", Object.is(a[5], -0) && !Object.is(a[5], 0));
check("double NaN", Number.isNaN(a[6]));
check("double inf", a[7] === Infinity && a[8] === -Infinity);
a.push("x"); // -> elements
eqArr("to elements", a, [-2147483648, 2147483647, 2, 4, 1.5, -0, NaN, Infinity, -Infinity, "x"]);
a.push({ v: 1 }); a.push(undefined); a.push(null); a.push(true); a.push(10n);
check("elements tail", a[10].v === 1 && a[11] === undefined && a[12] === null && a[13] === true && a[14] === 10n);

// Direct SMI -> elements, double-first arrays
let b = [1, 2]; b[0] = "s"; eqArr("smi->elements", b, ["s", 2]);
let c = [0.5, 1.5]; c.push(2); c.push(3.25); eqArr("double first", c, [0.5, 1.5, 2, 3.25]);
let d = [2.0, 4.0]; // integral doubles: SMI or double kind, same values
check("integral doubles", d[0] === 2 && d[1] === 4 && Object.is(d[0], 2));
d.push(0.5); eqArr("integral then frac", d, [2, 4, 0.5]);

// Holes in every kind
let h = [1, , 3]; h.length = 6;
check("smi holes", h.length === 6 && !(1 in h) && !(5 in h) && h[0] === 1 && h[2] === 3);
h[1] = 2.5; // double with holes
check("double holes", h[1] === 2.5 && !(3 in h) && h[2] === 3);
h[3] = "z";
check("elements holes", h[3] === "z" && !(4 in h) && h[0] === 1);
delete h[0];
check("delete hole", !(0 in h) && h.length === 6);
let h2 = new Array(5); h2[4] = 9;
check("presized holes", h2.length === 5 && !(0 in h2) && h2[4] === 9);
h2.push(0.5); check("presized double", h2[5] === 0.5 && !(0 in h2));

// Length grow/shrink across kinds
let l = [1.5, 2.5, 3.5]; l.length = 1; eqArr("shrink double", l, [1.5]);
l.length = 4; check("grow double holes", l.length === 4 && !(3 in l) && l[0] === 1.5);
l[3] = 7; check("grow fill values", l[0] === 1.5 && l[3] === 7);
check("grow fill holes", !(1 in l) && !(2 in l));
let l2 = []; for (let i = 0; i < 2000; i++) l2.push(i);
l2.length = 10; check("shrink smi realloc", l2.length === 10 && l2[9] === 9);
l2.length = 3000; l2[2999] = 1.5;
check("grow smi->double sparse-ish", l2.length === 3000 && l2[2999] === 1.5 && l2[9] === 9 && !(100 in l2));

// pop/shift/unshift/splice/slice/concat/reverse/fill/copyWithin
let p = [1, 2, 3.5]; check("pop double", p.pop() === 3.5 && p.length === 2);
check("pop smi-after-double", p.pop() === 2 && p.pop() === 1 && p.pop() === undefined);
let q = [1.5, 2.5]; q.unshift(0.5); eqArr("unshift double", q, [0.5, 1.5, 2.5]);
let sp = [1, 2, 3, 4]; let removed = sp.splice(1, 2, 9.5);
eqArr("splice result", sp, [1, 9.5, 4]); eqArr("splice removed", removed, [2, 3]);
let sl = [1.5, , 3.5].slice(0, 3);
check("slice double holes", sl.length === 3 && !(1 in sl) && sl[0] === 1.5 && sl[2] === 3.5);
eqArr("concat", [1, 2].concat([0.5], ["x"]), [1, 2, 0.5, "x"]);
let rv = [1, 2.5, 3]; rv.reverse(); eqArr("reverse double", rv, [3, 2.5, 1]);
let fl = [1, 2, 3]; fl.fill(0.5, 1); eqArr("fill double", fl, [1, 0.5, 0.5]);
let cw = [1, 2, 3, 4]; cw.copyWithin(0, 2); eqArr("copyWithin smi", cw, [3, 4, 3, 4]);
let cw2 = [1.5, 2.5, 3.5]; cw2.copyWithin(1, 0); eqArr("copyWithin double", cw2, [1.5, 1.5, 2.5]);

// Sort: numeric default (string order), comparator, holes/undefined
let s1 = [10, 9, 1, 2]; s1.sort(); eqArr("sort default smi", s1, [1, 10, 2, 9]);
let s2 = [3.5, 1.5, 2.5, -0, NaN]; s2.sort((x, y) => x - y);
check("sort comparator double", s2[0] === -0 || Object.is(s2[0], -0));
check("sort comparator double order", s2[1] === 1.5 && s2[2] === 2.5 && s2[3] === 3.5 && Number.isNaN(s2[4]));
let s3 = [3, undefined, 1, , 2]; s3.sort((x, y) => x - y);
check("sort holes/undefined", s3[0] === 1 && s3[1] === 2 && s3[2] === 3 && s3[3] === undefined && !(4 in s3) && s3.length === 5);
let s4 = []; for (let i = 0; i < 500; i++) s4.push(500 - i);
s4.sort((x, y) => x - y);
check("sort smi large", s4[0] === 1 && s4[499] === 500);
let s5 = []; for (let i = 0; i < 500; i++) s5.push((500 - i) * 0.5);
s5.sort((x, y) => x - y);
check("sort double large", s5[0] === 0.5 && s5[499] === 250);

// Iteration / spread / destructuring / varargs
let sum = 0; for (const v of [1, 2, 3]) sum += v; check("for-of smi", sum === 6);
sum = 0; for (const v of [1.5, 2.5]) sum += v; check("for-of double", sum === 4);
let it = [10, 20][Symbol.iterator]();
check("iterator smi", it.next().value === 10 && it.next().value === 20 && it.next().done === true);
let spread = [...[1, 2.5, "x"]]; eqArr("spread", spread, [1, 2.5, "x"]);
function add3(x, y, z) { return x + y + z; }
check("spread call smi", add3(...[1, 2, 3]) === 6);
check("spread call double", add3(...[1.5, 2.5, 3]) === 7);
let [d1, d2] = [7, 8.5]; check("destructure", d1 === 7 && d2 === 8.5);
check("Array.from smi", Array.from([1, 2]).join() === "1,2");
check("Array.of double", Array.of(1.5, 2).join() === "1.5,2");

// Fusion methods over each kind, incl. result-kind transitions
function hot(f) { let r; for (let i = 0; i < 50; i++) r = f(); return r; }
eqArr("map smi", hot(() => [1, 2, 3].map(x => x * 2)), [2, 4, 6]);
eqArr("map smi->double result", hot(() => [1, 2, 3].map(x => x * 0.5)), [0.5, 1, 1.5]);
eqArr("map double", hot(() => [1.5, 2.5].map(x => x * 2 + 1)), [4, 6]);
eqArr("map ->elements result", hot(() => [1, 2].map(x => "v" + x)), ["v1", "v2"]);
eqArr("filter smi", hot(() => [1, 2, 3, 4].filter(x => x % 2 === 0)), [2, 4]);
eqArr("filter double", hot(() => [1.5, 2.5, 3.5].filter(x => x > 2)), [2.5, 3.5]);
check("reduce smi", hot(() => [1, 2, 3].reduce((acc, x) => acc + x, 0)) === 6);
check("reduce double", hot(() => [1.5, 2.5].reduce((acc, x) => acc + x, 0)) === 4);
check("reduceRight", hot(() => [1, 2, 3].reduceRight((acc, x) => acc - x, 0)) === -6);
let fe = 0; hot(() => [1.5, 2.5].forEach(x => { fe += x; }));
check("forEach double", fe === 200);
check("some/every/find", hot(() => [1, 2, 3].some(x => x === 2)) === true &&
  hot(() => [1.5, 2.5].every(x => x > 1)) === true &&
  hot(() => [1.5, 2.5].find(x => x > 2)) === 2.5 &&
  hot(() => [1, , 3].findIndex(x => x === undefined)) === 1);
let big = []; for (let i = 0; i < 5000; i++) big.push(i);
check("map large smi", hot(() => big.map(x => x + 1)[4999]) === 5000);
let bigd = []; for (let i = 0; i < 5000; i++) bigd.push(i * 0.5);
check("map large double", hot(() => bigd.map(x => x * 2)[4999]) === 4999);
check("filter large", hot(() => big.filter(x => x % 2 === 0).length) === 2500);

// indexOf/includes/join/toString/JSON
check("indexOf smi", [1, 2, 3].indexOf(2) === 1 && [1, 2].indexOf(9) === -1);
check("indexOf double", [1.5, NaN].indexOf(NaN) === -1 && [1.5, NaN].includes(NaN) === true);
check("includes -0", [-0].includes(0) === true && [0].includes(-0) === true);
check("join smi", [1, 2, 3].join("-") === "1-2-3");
check("join double", [1.5, -0, NaN].join() === "1.5,0,NaN");
check("join holes", [1, , 3].join() === "1,,3");
check("toString", [1.5, 2].toString() === "1.5,2");
check("JSON smi", JSON.stringify([1, 2, 3]) === "[1,2,3]");
check("JSON double", JSON.stringify([1.5, -0, NaN, Infinity]) === "[1.5,0,null,null]");
check("JSON holes", JSON.stringify([1, , 3]) === "[1,null,3]");

// Map/Set keys from numeric arrays (integral double == SMI key)
let m = new Map(); m.set([2.5, 3.5][1] - 1.5, "two"); // 2 as double-derived
check("map key integral double", m.get(2) === "two" && m.has(2.0));
let st = new Set([1, 2.5, 3]); st.add(1.0); st.add(2.5);
check("set dedup numeric", st.size === 3);
let m2 = new Map(); m2.set(-0, "zero"); check("map -0 key", m2.get(0) === "zero" && m2.get(-0) === "zero");

// Frozen / sealed / non-extensible / defineProperty
let fz = Object.freeze([1, 2.5, 3]);
check("frozen read", fz[0] === 1 && fz[1] === 2.5 && Object.isFrozen(fz));
try { fz[0] = 9; } catch (e) {}
check("frozen store ignored/throws", fz[0] === 1);
try { fz.push(4); } catch (e) {}
check("frozen push", fz.length === 3);
let sealed = Object.seal([1, 2]); sealed[0] = 9.5;
check("sealed store", sealed[0] === 9.5 && sealed.length === 2);
let ne = Object.preventExtensions([1, 2]); ne[0] = 5;
check("preventExtensions store", ne[0] === 5);
try { ne.push(3); } catch (e) {}
check("preventExtensions push", ne.length === 2);
let dp = [1, 2, 3];
Object.defineProperty(dp, "1", { value: 9, writable: false });
check("defineProperty readonly", dp[1] === 9 && dp[0] === 1 && dp[2] === 3);
let dp2 = [1.5, 2.5];
Object.defineProperty(dp2, "0", { get() { return 42; } });
check("defineProperty getter", dp2[0] === 42 && dp2[1] === 2.5);

// Species
class MyArr extends Array {}
let ma = new MyArr(1, 2, 3);
let mapped = ma.map(x => x * 0.5);
check("species map", mapped instanceof MyArr && mapped[1] === 1);
let sliced = ma.slice(1);
check("species slice", sliced instanceof MyArr && sliced.length === 2 && sliced[0] === 2);

// Proto index property + holes, accessor on proto
let proto = [100];
let child = [1, , 3]; Object.setPrototypeOf(child, proto);
check("proto hole fill", child[1] === undefined || child[1] === 100); // proto[1] absent
proto[1] = 200;
check("proto hole fill 2", child[1] === 200);

// Ordinary object with index props (dense storage on non-array)
let obj = {}; obj[0] = 1; obj[1] = 2.5; obj[2] = "x";
check("object index props", obj[0] === 1 && obj[1] === 2.5 && obj[2] === "x");
check("object keys", Object.keys(obj).join() === "0,1,2");

// Arguments object
function argsFn() { return arguments; }
let args = argsFn(1, 2.5, "x");
check("arguments", args[0] === 1 && args[1] === 2.5 && args[2] === "x" && args.length === 3);

// Typed array sanity (separate representation, must not break)
let ta = new Float64Array([1.5, 2.5]); ta[0] = 3;
check("typed array", ta[0] === 3 && ta[1] === 2.5);

// GC churn with live numeric arrays
let live = []; for (let i = 0; i < 10000; i++) live.push(i);
let lived = []; for (let i = 0; i < 10000; i++) lived.push(i * 0.5);
for (let r = 0; r < 200; r++) { let junk = []; for (let i = 0; i < 1000; i++) junk.push({ i }); }
let lsum = 0; for (let i = 0; i < live.length; i++) lsum += live[i];
check("gc live smi", lsum === 49995000);
let ldsum = 0; for (let i = 0; i < lived.length; i++) ldsum += lived[i];
check("gc live double", ldsum === 24997500);

// --- kernel fast paths ---
function eq(actual, expected, name) { check(name, Object.is(actual, expected)); }
{
  const a = [10, 9, 80, 100, 2]; a.sort(); eq(a.join(","), "10,100,2,80,9", "sort default smi");
  const d = [1.5, 10.25, 2.5, -0, 0, NaN, Infinity, -Infinity]; d.sort();
  eq(d.map(String).join("|"), "-Infinity|0|0|1.5|10.25|2.5|Infinity|NaN", "sort default dbl");
  const h = [3, , 1, , 2]; h.sort(); eq(h.length, 5, "sort holes len");
  eq(h[0], 1, "sort holes 0"); eq(3 in h, false, "sort holes tail1"); eq(4 in h, false, "sort holes tail2");
  const ts = [3, , 1].toSorted(); eq(ts.join(","), "1,3,", "toSorted holes");
  eq(2 in ts, true, "toSorted undefined present");
  const r = [1, , 3]; r.reverse(); eq(r[0], 3, "reverse holes 0"); eq(1 in r, false, "reverse holes mid"); eq(r[2], 1, "reverse holes 2");
  const tr = [1, , 3].toReversed(); eq(tr[1], undefined, "toReversed hole undef"); eq(1 in tr, true, "toReversed present");
  eq([1, NaN, 3].indexOf(NaN), -1, "indexOf NaN");
  eq([1, NaN, 3].includes(NaN), true, "includes NaN");
  eq([-0].indexOf(0), 0, "indexOf -0");
  eq([,].includes(undefined), true, "includes hole undef");
  eq([,].indexOf(undefined), -1, "indexOf hole undef");
  eq(["a", "b"].indexOf("b"), 1, "indexOf string elements");
  eq([1, "x", 2].lastIndexOf(2), 2, "lastIndexOf mixed");
  eq([1.5, 2].indexOf(2), 1, "indexOf smi in dbl");
  eq([1, 2].indexOf(2.0), 1, "indexOf dbl search smi array");
  eq([1, , 3].join("-"), "1--3", "join holes");
  eq([1.5, 2].join(), "1.5,2", "join dbl default sep");
  eq([1, 2].join("é"), "1é2", "join two-byte sep");
  eq([1, 2].join({ toString: () => "+" }), "1+2", "join sep conversion");
  const f = [1, 2, 3]; f.fill(0.5, 1); eq(f.join(","), "1,0.5,0.5", "fill transition");
  const f2 = [1, 2, 3]; f2.fill("x"); eq(f2.join(","), "x,x,x", "fill elements");
  const cw = [1, , 3, 4]; cw.copyWithin(0, 2); eq(cw[0], 3, "copyWithin 0"); eq(cw[1], 4, "copyWithin 1");
  const cw2 = [1, 2, 3, 4]; cw2.copyWithin(1, 0, 3); eq(cw2.join(","), "1,1,2,3", "copyWithin overlap");
  const fr = Object.freeze([3, 1, 2]); eq(fr.indexOf(1), 1, "frozen indexOf");
  let threw = false; try { fr.sort(); } catch (e) { threw = e instanceof TypeError; }
  eq(threw, true, "frozen sort throws");
  const big = []; for (let i = 0; i < 2000; i++) big.push((i * 7919) % 2000);
  const ref = big.slice().sort((x, y) => String(x) < String(y) ? -1 : String(x) > String(y) ? 1 : 0);
  big.sort(); eq(big.join(","), ref.join(","), "sort default large vs ref");
}
console.log(failures === 0 ? "elements_kind_correct OK" : ("FAILURES " + failures));
