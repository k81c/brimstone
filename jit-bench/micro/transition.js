function make(n) {
  let s = 0;
  for (let i = 0; i < n; i++) {
    const o = {};
    o.a = i; o.b = i + 1; o.c = i + 2; o.d = i + 3; o.e = i + 4; o.f = i + 5;
    o.g = i + 6; o.h = i + 7; o.i = i + 8; o.j = i + 9; o.k = i + 10; o.l = i + 11;
    s += o.a + o.f + o.l;
  }
  return s;
}
function literal(n) {
  let s = 0;
  for (let i = 0; i < n; i++) { const o = { x: i, y: i + 1, z: i + 2 }; s += o.x + o.y + o.z; }
  return s;
}
console.log(make(200000), literal(200000));
