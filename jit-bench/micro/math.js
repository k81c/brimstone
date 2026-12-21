const vals = [0, -0, 1.5, -1.5, -0.5, 2147483647.9, 2147483648.5, -2147483648.5, NaN, Infinity, -Infinity, -2147483648, 5, -5, "3.7", null, true];
for (const name of ["floor","ceil","trunc","abs"]) {
  let out = [];
  for (let i = 0; i < 2000; i++) for (const v of vals) out.push(Object.is(Math[name](v), -0) ? "-0" : String(Math[name](v)));
  console.log(name, out.slice(0, vals.length).join(","));
}
function f(n) { let s = 0; for (let i = 0; i < n; i++) s += Math.floor(i * 1.5) + Math.abs(-i); return s; }
console.log(f(500000));
