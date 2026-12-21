function f(n) {
  const a = { x: 0 }, b = { p: 0, x: 0 }, c = { p: 0, q: 0, x: 0 }, d = { p: 0, q: 0, r: 0, x: 0 };
  const arr = [a, b, c, d];
  let s = 0;
  for (let i = 0; i < n; i++) { const o = arr[i & 3]; o.x = i; s += o.x; }
  return s;
}
console.log(f(400000));
