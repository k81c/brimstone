// Transition-heavy: fresh object gains 20 dynamic string-key props, repeatedly.
function build(n) {
  let out = 0;
  for (let k = 0; k < n; k++) {
    const o = {};
    for (let i = 0; i < 20; i++) o["ev" + i] = i + k;
    out += o.ev0 + o.ev19;
  }
  return out;
}
console.log(build(100000));
