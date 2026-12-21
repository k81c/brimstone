function step(v, cb) { cb(v + 1); }
let out = 0;
for (let k = 0; k < 5000; k++) { let v = k; for (let i = 0; i < 100; i++) step(v, (x) => { v = x * 2 - 1; }); out += v % 100003; }
console.log("chain", out);
// throw identity + side effect exactly once
let calls = 0; const sentinel = { tag: "sentinel" };
function step2(v, cb) { return cb(v + 1); }
for (let i = 0; i < 50; i++) step2(i, (x) => x);
try { step2(1, (x) => { calls++; throw sentinel; }); console.log("no-throw"); }
catch (e) { console.log("throw", e === sentinel, calls); }
// non-function callee
try { step2(1, 42); console.log("no-typeerror"); } catch (e) { console.log("typeerror", e instanceof TypeError); }
// return value through
console.log("ret", step2(41, (x) => x + 1));
// polymorphic cb
let s = 0; for (let i = 0; i < 1000; i++) s += step2(i, i % 2 ? (x) => x * 2 : (x) => x + 3);
console.log("poly", s);
// deep nesting via step
function nest(n, cb) { if (n === 0) return cb(0); return nest(n - 1, (x) => cb(x + 1)); }
console.log("nest", nest(200, (x) => x));
// this / sloppy boxing observed by cb
function step3(v, cb) { return cb(v); }
console.log("this", step3(1, function () { return typeof this; }));
console.log("all ok");
