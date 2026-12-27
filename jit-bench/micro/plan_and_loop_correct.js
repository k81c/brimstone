// Calls and loops whose compiled form once gave a wrong answer. Each runs hot
// with one kind of operand and then meets another.
let fails = 0;
const show = v => Array.isArray(v) ? "[" + v.map(show).join() + "]" : Object.is(v, -0) ? "-0" : typeof v + " " + String(v);
function eq(got, want, name) { got = show(got); want = show(want); if (got !== want && fails++ < 20) console.log("FAIL", name, got, want); }
const N = 6000, LATE = N - 40;

// Writes to arguments stay in the callee, also if the call is run again.
function scale(a, b) { a = a + 1; return a * b; } function dflt(a, b) { if (b === undefined) b = 5; return a + b; } function down(a) { while (a > 3) a = a - 1; return a; }
for (let i = 0; i < N; i++) {
  const x = i > LATE && i & 1 ? "2" : 2, y = i > LATE && i & 2 ? "3" : 3;
  eq([scale(x, y), dflt(x), dflt(x, y), down(y), x, y], [(x + 1) * y, x + 5, x + y, y, x, y], "arguments");
}
// A side effect happens once per call.
let n = 0;
const once = [
  [x => { let y = x | 0; n++; y = y >>> 0; return y & 7; }, 1, -1], [x => { let y = x | 0; n++; y = y < 3; return y + 1; }, 1, 5],
  [x => { let v = 1; n++; if (x) v = 2; return v; }, 1, ""], [x => { let v = x - 0; n++; if (x) v = 3; return v; }, 1, "0"],
  [(x, o) => { n++; return o.p; }, 1, 1], [x => { n++; return x | 0; }, 1, "7"], [x => { n++; x = !x; return x; }, 0, "a"],
];
const wants = [[1, 7], [2, 1], [2, 1], [3, 3], [4, 4], [1, 7], [true, false]];
once.forEach(([f, warm, late], k) => {
  n = 0; const o = { p: 4 }; let r;
  for (let i = 0; i < N; i++) { r = f(i > LATE ? late : warm, o); if (i === LATE) eq(r, wants[k][0], "once warm " + k); }
  eq([r, n], [wants[k][1], N], "once " + k);
});
// Negative zero and remainders of any size.
const ops = [a => a % -1, a => a % 3, (a, b) => a % b, a => a * -1, (a, b) => a * b, a => -a, (a, b) => a / b];
for (const [k, a, b, want] of [[0, -1, 0, -0], [0, 1, 0, 0], [0, -2147483648, 0, -0], [1, -3, 0, -0], [1, 3, 0, 0], [1, -4, 0, -1], [2, -6, 3, -0], [2, 6, -3, 0], [2, 5, 0, NaN], [3, 0, 0, -0], [3, 5, 0, -5], [4, -1, 0, -0], [4, 0, -7, -0],
  [4, 0, 7, 0], [4, 0, 0, 0], [5, 0, 0, -0], [6, 0, -1, -0], [1, 1e300, 0, 1e300 % 3], [2, 1e300, 3, 0], [2, -1e300, 7, -1], [2, 1e20, 3, 1], [2, 5.5, 2, 1.5], [2, -5.5, 2, -1.5], [2, 3, Infinity, 3], [2, Infinity, 3, NaN]]) {
  let r; for (let i = 0; i < 300; i++) r = ops[k](a, b); if (k === 1 && a === 1e300) { eq(r, 0, "rem big"); continue; } eq(r, want, "op " + k + " " + a + " " + b);
}
function remLoop(b) { let h; for (let i = 0; i < 20000; i++) h = (-6 - (i & 0)) % b; return h; } eq([remLoop(3), remLoop(-6), remLoop(4)], [-0, -0, -2], "rem loop");
function remSum(m) { let s = 0; for (let i = -10000; i < 10000; i++) if (i % m === 0) s += 1 / (i % m || 1); return s; } eq(remSum(5), 4000, "rem compare");
// Loops that keep a value as a double while a comparison looks at it.
function mixed(a, b) { let v = 0; a = -5; for (let i = 0; i < 3; i++) { if (a !== a) b = a; a = v; v = a - a; b = b + v; } return [a, v, b]; }
function doubles(a, b) { let p = 0, q = 0, r = 0, s = 0; for (let i = 0; i < 6; i++) { p = p + 0.5; q = q + p; r = q; s = r - p; if (r === 3) b++; a = s; s--; } return [p, q, r, s, a, b]; }
function nots(a) { let v = a, w = 0; for (let i = 0; i < 5; i++) { w = v; if (!w) w = w + 1; v = v * 0.5; v = v + w; } return [v, w]; }
for (let i = 0; i < N; i++) {
  const x = i > LATE && i & 1 ? 4294967295 : i & 2 ? 0.5 : -1;
  eq(mixed(x, 7), [0, 0, 7], "mixed"); eq(doubles(x, 1), [3, 10.5, 10.5, 6.5, 7.5, 2], "doubles"); eq(nots(0), [5.0625, 3.375], "nots"); if (fails) break;
}
// Array elements indexed by a value that lives in a slot.
function walk(b, c) { let v = 1; for (let i = 0; i < c.length; i++) v = c[v & 3]; return [v, b]; }
for (let i = 0; i < 3000; i++) eq(walk(1, [0, 0, 3, 3]), [0, 1], "element");
// Loop counters survive every operation of the body.
const steps = [(c, a) => { for (let i = 0; i < 7; i++) c = c << 1; return c; }, (c, a) => { for (let i = 0; i < 7; i++) c = c << a; return c; }, (c, a) => { for (let i = 0; i < 7; i++) c = c >> a; return c; }, (c, a) => { for (let i = 0; i < 7; i++) c = c >>> a; return c; },
  (c, a) => { for (let i = 0; i < 7; i++) c = c * 3; return c; }, (c, a) => { for (let i = 0; i < 7; i++) c = c * a; return c; }, (c, a) => { for (let i = 0; i < 7; i++) if (c === i) c = c + 9; return c; }, (c, a) => { for (let i = 0; i < 7; i++) c = !c; return c; }];
[640, 640, 0, 0, 10935, 5, 14, false].forEach((want, k) => { let r; for (let i = 0; i < 3000; i++) r = steps[k](5, 1); eq(r, want, "counter " + k); });
// Loops that are entered in the middle, at the head of an inner loop.
function inner(n) { let z = 0, i = 0, k = 0; for (;;) { z = 7; k = 0; while (k < 40) k = k + 1; i++; if (i < n) {} else break; } return i; }
function innerDo(n) { let i = 0, k = 0, s = 0; for (;;) { k = 0; do { k = k + 1; } while (k < 3); s = s + i; i++; if (i < n) {} else break; } return s; }
eq(inner(300), 300, "inner cold"); for (let i = 0; i < 500; i++) { eq(inner(30), 30, "inner"); eq(innerDo(30), 435, "inner do"); } eq([inner(3000), innerDo(3000)], [3000, 4498500], "inner long");
// Loops whose head is entered from an outer loop.
function shared(n) { let i = 0, j = 0, s = 0, z = 0; do { for (;;) { z = 7; s = s + i; i++; if (i < n) {} else break; } i = 0; j++; } while (j < 10); return [s, i, j]; }
function flagged(n) { let x = 0.5, i = 0, j = 0, flag = true; for (;;) { while (flag) { x = x + x; x = x * 0.5; i++; if (i >= n) flag = false; } j++; if (j >= 10) break; i = 0; x = 3; flag = true; } return [x, i, j]; }
for (const n of [5, 300]) for (let k = 0; k < 200; k++) { eq(shared(n), [n * (n - 1) * 5, 0, 10], "shared"); eq(flagged(n), [3, n, 10], "flagged"); }
// Loop values that every pass takes for doubles.
function nullish(n) { let a = 0.5, b = 0.5, c = 0.5; for (let i = 0; i < n; i++) { a = a + a; a = a + a; a = a - a; a = a + a + 0.5; a = a + a - a; b = b + b; b = b + b; b = b - b; b = b + b + 0.5; b = b + b - b; c = c + 0.5; c ??= 0.25; c = c + 0.5; } return [a, b, c]; }
function skip(a, b) { let e = 0.5; for (let i = 0; i < 9; i++) { b += a; if (i <= e) continue; a = e - b; } return [a, b, e]; }
function nested(a) { let b = 0, e = 1; for (let i = 0; i < 9; i++) for (let j = 0; j < 3; j++) { b = e - i; if (i <= i) e = e * a; a = b + e; } return [a, b, e]; }
for (let i = 0; i < 2000; i++) { eq(nullish(9), [0.5, 0.5, 9.5], "nullish"); eq(skip(1, 2), [0, 0.5, 0.5], "skip"); eq(nested(2), [Infinity, Infinity, Infinity], "nested"); }
// A fused builtin call replaces what was known about its register.
let calls = 0; function fused(x, s) { let r = x - 0; r = s.trim(); calls++; return r - 1; }
for (let i = 0; i < N; i++) eq(fused(1, i > LATE ? " q " : " 5 "), i > LATE ? NaN : 4, "fused"); eq(calls, N, "fused once");
if (fails) throw Error("plan_and_loop_correct: " + fails + " failures");
console.log("plan_and_loop_correct OK");
