// Upper bounds for reusing property loads (TECHNIQUE_SURVEY.md section 2.2, rows 13-15).
// Each pair computes the same value: the engine reloads on the left, the source reuses on the right.
function same(o, n) { let s = 0; for (let i = 0; i < n; i++) { s = (s + o.x + o.x + o.x + o.x) | 0; } return s; }
function sameLocal(o, n) { let s = 0; for (let i = 0; i < n; i++) { let x = o.x; s = (s + x + x + x + x) | 0; } return s; }
function mixed(o, n) { let s = 0; for (let i = 0; i < n; i++) { s = (s + o.x + o.y + o.x + o.y) | 0; } return s; }
function mixedLocal(o, n) { let s = 0; for (let i = 0; i < n; i++) { let x = o.x, y = o.y; s = (s + x + y + x + y) | 0; } return s; }
function chain(o, n) { let s = 0; for (let i = 0; i < n; i++) { s = (s + o.a.b.c) | 0; } return s; }
function chainHoisted(o, n) { let s = 0; const t = o.a.b.c; for (let i = 0; i < n; i++) { s = (s + t) | 0; } return s; }
function field(o, n) { o.v = 0; for (let i = 0; i < n; i++) { o.v = (o.v + i) | 0; } return o.v; }
function fieldLocal(o, n) { let v = 0; for (let i = 0; i < n; i++) { v = (v + i) | 0; } o.v = v; return v; }

const N = 10000000;
function best(f) {
  const o = { x: 1, y: 2, v: 0, a: { b: { c: 1 } } };
  f(o, 1000);
  let ms = Infinity, value;
  for (let r = 0; r < 5; r++) {
    const start = Date.now();
    value = f(o, N);
    ms = Math.min(ms, Date.now() - start);
  }
  return [ms, value];
}
for (const [name, f, g] of [
  ["same field x4", same, sameLocal],
  ["two fields x2", mixed, mixedLocal],
  ["o.a.b.c", chain, chainHoisted],
  ["o.v accumulate", field, fieldLocal],
]) {
  const [a, va] = best(f), [b, vb] = best(g);
  if (va !== vb) throw new Error(name + ": " + va + " != " + vb);
  console.log(name, a, "->", b, "ms");
}
