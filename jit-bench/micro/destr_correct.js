let fails = 0;
function eq(actual, expected, name) {
  const a = JSON.stringify(actual), e = JSON.stringify(expected);
  if (a !== e) { fails++; console.log("FAIL", name, a, e); }
}
function hot(fn, n) { let r; for (let i = 0; i < (n || 300); i++) r = fn(i); return r; }

// spread basic + override order
eq(hot(() => { const m = { ...{a:1,b:2,c:3}, c: 9, d: 4 }; return [m.a,m.b,m.c,m.d,Object.keys(m).join(",")]; }),
   [1,2,9,4,"a,b,c,d"], "spread");
// spread nullish / primitive
eq(hot(() => ({ ...null, ...undefined, a: 1 }).a), 1, "spread nullish");
eq(hot(() => { const m = { ..."ab" }; return [m[0], m[1], Object.keys(m).join(",")]; }), ["a","b","0,1"], "spread string");
// getter order/count in spread
let log = [];
const src = {};
Object.defineProperty(src, "x", { enumerable: true, get() { log.push("x"); return 1; } });
Object.defineProperty(src, "y", { enumerable: true, get() { log.push("y"); return 2; } });
Object.defineProperty(src, "z", { enumerable: false, get() { log.push("z"); return 3; } });
eq(hot(() => { log = []; const m = { ...src }; return [m.x, m.y, "z" in m, log.join(",")]; }),
   [1,2,false,"x,y"], "spread getter");
// symbol keys spread + rest
const sym = Symbol("s");
eq(hot(() => { const m = { ...{ [sym]: 7, a: 1 } }; return [m[sym], m.a]; }), [7,1], "spread symbol");
eq(hot(() => { const { a, ...rest } = { a: 1, [sym]: 7, b: 2 }; return [a, rest[sym], rest.b, Object.keys(rest).join(",")]; }),
   [1,7,2,"b"], "rest symbol");
// non-enumerable + accessor non-enumerable skipped without getter call
let called = 0;
const src2 = { a: 1 };
Object.defineProperty(src2, "h", { enumerable: false, value: 9 });
Object.defineProperty(src2, "g", { enumerable: false, get() { called++; return 9; } });
eq(hot(() => { const m = { ...src2 }; return [m.a, "h" in m, "g" in m, called]; }), [1,false,false,0], "non-enum");
// rest excludes computed key
eq(hot(() => { const k = "b"; const { [k]: v, ...rest } = { a: 1, b: 2, c: 3 }; return [v, Object.keys(rest).join(",")]; }),
   [2,"a,c"], "rest computed");
// rest of nullish throws; defaults
let threw = "";
try { hot(() => { const { ...rest } = null; return rest; }); } catch (e) { threw = e.constructor.name; }
eq(threw, "TypeError", "rest null throws");
eq(hot(() => { const { a = 5, b = 6 } = { a: undefined, b: 2 }; return [a, b]; }), [5,2], "defaults");
// frozen source spread; dest existing non-configurable via literal? use assign-like spread onto existing key shapes
eq(hot(() => { const m = { ...Object.freeze({a:1,b:2}), b: 3 }; return [m.a, m.b]; }), [1,3], "frozen source");
// integer keys order
eq(hot(() => Object.keys({ ...{b:1, 2:2, 1:3, a:4} }).join(",")), "1,2,b,a", "int keys");
// Object.values/keys/entries
eq(hot(() => Object.values({b:2,a:1,[sym]:9})), [2,1], "values");
eq(hot(() => Object.keys({b:2,a:1,[sym]:9})), ["b","a"], "keys");
eq(hot(() => Object.entries({b:2,a:1})), [["b",2],["a",1]], "entries");
eq(hot(() => Object.values({2:"b",1:"a",c:"d"})), ["a","b","d"], "values int keys");
let vlog = [];
const vsrc = {};
Object.defineProperty(vsrc, "x", { enumerable: true, get() { vlog.push("x"); return 1; } });
eq(hot(() => { vlog = []; return [Object.values(vsrc), vlog.join(",")]; }), [[1],"x"], "values getter");
threw = "";
try { hot(() => Object.values(null)); } catch (e) { threw = e.constructor.name; }
eq(threw, "TypeError", "values null throws");
eq(hot(() => Object.values("ab")), ["a","b"], "values string");
eq(hot(() => { const v = Object.values; return v.call(null, {a:1}); }), [1], "values detached");
// override after warmup
const savedValues = Object.values;
hot(() => Object.values({a:1}));
Object.values = () => ["overridden"];
eq(hot(() => Object.values({a:1}), 5), ["overridden"], "values override");
Object.values = savedValues;
eq(hot(() => Object.values({a:1}), 5), [1], "values restored");
// array destructure iterator override + close
let closed = 0, nexts = 0;
const iterable = { [Symbol.iterator]() { let i = 0; return {
  next() { nexts++; return i < 5 ? { value: i++, done: false } : { value: undefined, done: true }; },
  return() { closed++; return {}; } }; } };
eq(hot(() => { closed = 0; nexts = 0; const [a, b] = iterable; return [a, b, closed, nexts]; }),
   [0,1,1,2], "iter close");
eq(hot(() => { const [a, ...tail] = [1,2,3,4]; return [a, tail]; }), [1,[2,3,4]], "arr rest");
eq(hot(() => { const arr = [1, , 3]; const [a, b, c] = arr; return [a, b, c]; }), [1,null,3].map(x=>x===null?undefined:x), "holes");
// exception identity in getter during spread
const sentinel = new Error("boom");
const esrc = {};
Object.defineProperty(esrc, "x", { enumerable: true, get() { throw sentinel; } });
let caught = null;
try { hot(() => ({ ...esrc })); } catch (e) { caught = e; }
eq(caught === sentinel, true, "getter exception identity");
// wide object (external properties) spread/rest/values
eq(hot(() => { const o = {}; for (let i = 0; i < 30; i++) o["k"+i] = i;
  const m = { ...o, k0: 99 }; const { k1, ...rest } = m;
  return [m.k0, m.k29, k1, rest.k29, Object.values(rest).length]; }),
  [99,29,1,29,29], "wide");
// map-mode-ish: delete then spread
eq(hot(() => { const o = {a:1,b:2,c:3}; delete o.b; const m = { ...o }; return [m.a, "b" in m, m.c]; }),
   [1,false,3], "after delete");
// proto props not copied
eq(hot(() => { const o = Object.create({p: 9}); o.a = 1; const m = { ...o }; return [m.a, "p" in m]; }),
   [1,false], "proto not copied");
console.log(fails === 0 ? "all ok" : fails + " failures");
