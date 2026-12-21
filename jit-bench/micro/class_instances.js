"use strict";
class Counter {
  constructor(start) { this.value = start; this.history = []; }
  inc(d) { this.value += d; this.history.push(this.value); return this.value; }
  reset() { this.value = 0; this.history.length = 0; }
}
class Point {
  constructor(x, y) { this.x = x; this.y = y; }
  dist2() { return this.x * this.x + this.y * this.y; }
  move(dx, dy) { this.x += dx; this.y += dy; return this; }
}
function classInstances(n) {
  let out = 0;
  for (let k = 0; k < n; k++) {
    const c = new Counter(k);
    const p = new Point(3, 4);
    for (let i = 0; i < 100; i++) { c.inc(i % 7); p.move(1, -1); }
    out += c.value + p.dist2() + c.history.length;
  }
  return out;
}
const t=Date.now(); console.log(classInstances(5000), Date.now()-t);
