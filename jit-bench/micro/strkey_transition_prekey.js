const keys = [];
for (let i = 0; i < 20; i++) keys.push("ev" + i);
function build(n) {
  let out = 0;
  for (let k = 0; k < n; k++) {
    const o = {};
    for (let i = 0; i < 20; i++) o[keys[i]] = i + k;
    out += o.ev0 + o.ev19;
  }
  return out;
}
console.log(build(100000));
