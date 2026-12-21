function closureHandlers(n) {
  let out = 0;
  for (let k = 0; k < n; k++) {
    const handlers = {};
    let total = 0;
    for (let i = 0; i < 20; i++) {
      const factor = i + 1;
      handlers["ev" + i] = (x) => { total += x * factor; return total; };
    }
    for (let i = 0; i < 200; i++) {
      out += handlers["ev" + (i % 20)](i % 5) % 89;
    }
  }
  return out;
}
console.log(closureHandlers(2000));
