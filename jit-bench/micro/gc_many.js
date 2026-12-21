// Many distinct hot functions with allocation churn between rounds:
// under clear-on-GC every collection forced 64-call function
// re-warmup + recompile for each of them; with GC-surviving
// identity admission and bodies persist.
const fns = [];
for (let k = 0; k < 120; k++) {
  // Distinct BytecodeFunction per entry (eval), not one template.
  fns.push(eval(`(function (x) {
    let s = x + ${k + 1};
    s += 1; s += 2; s += 3; s += 4;
    s += 5; s += 6; s += 7; s += 8;
    return s * 3 - ${k + 1};
  })`));
}
function churn(n) {
  let t = 0;
  for (let i = 0; i < n; i++) {
    const o = { a: i, b: "s" + (i % 89) };
    t += o.a;
    if (t > 100000000) t %= 999983;
  }
  return t;
}
let total = 0;
for (let round = 0; round < 60; round++) {
  for (let k = 0; k < fns.length; k++) {
    for (let i = 0; i < 40; i++) total += fns[k](i) % 97;
  }
  total += churn(6000) % 1000;
  total %= 1000000007;
}
console.log(total);
