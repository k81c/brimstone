// Wider: 60 props (external storage + possible map mode threshold).
function build(n) {
  let out = 0;
  for (let k = 0; k < n; k++) {
    const o = {};
    for (let i = 0; i < 60; i++) o["p" + i] = i;
    out += o.p0 + o.p59;
  }
  return out;
}
console.log(build(30000));
