// Realworld-like kernels: deterministic checksums, ms per kernel.
// Same style as bench.js but shaped like application code:
// object transforms, string processing, pipelines, classes,
// Map/Set, sorting, tree traversal, closures, regex, formatting.
"use strict";

function jsonTransform(n) {
  // Build records, transform, serialize manually, parse-ish scan.
  let out = 0;
  for (let k = 0; k < n; k++) {
    const rows = [];
    for (let i = 0; i < 50; i++) {
      rows.push({ id: i, name: "item" + i, price: i * 1.5 + 0.25, tags: ["a", "b" + (i % 5)], active: i % 3 !== 0 });
    }
    const active = rows.filter(r => r.active).map(r => ({ id: r.id, total: r.price * 2, label: r.name + ":" + r.tags[1] }));
    let s = "[";
    for (let i = 0; i < active.length; i++) {
      const r = active[i];
      s += '{"id":' + r.id + ',"total":' + r.total + ',"label":"' + r.label + '"}';
      if (i + 1 < active.length) s += ",";
    }
    s += "]";
    out += s.length + active[3].total;
  }
  return out;
}

function stringProcess(n) {
  const text = "The quick brown fox jumps over the lazy dog. Pack my box with five dozen liquor jugs! 0123456789";
  let out = 0;
  for (let k = 0; k < n; k++) {
    const words = text.split(" ");
    const upper = words.map(w => w.toUpperCase());
    const joined = upper.join("-");
    const replaced = joined.replace(/O/g, "0").replace(/E/g, "3");
    const parts = replaced.split("-").filter(w => w.length > 3);
    out += parts.length + replaced.length + parts[2].charCodeAt(1);
  }
  return out;
}

function arrayPipeline(n) {
  let out = 0;
  for (let k = 0; k < n; k++) {
    const a = [];
    for (let i = 0; i < 200; i++) a.push(i);
    const r = a.filter(x => x % 3 === 0).map(x => x * x + 1).filter(x => x % 2 === 0)
      .reduce((acc, x) => acc + x, 0);
    out += r % 100000;
  }
  return out;
}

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

function mapSetOps(n) {
  let out = 0;
  for (let k = 0; k < n; k++) {
    const m = new Map();
    const s = new Set();
    for (let i = 0; i < 200; i++) {
      const key = "k" + (i % 50);
      m.set(key, (m.get(key) || 0) + i);
      s.add(i % 80);
    }
    for (const [key, v] of m) out += v % 97 + key.length;
    out += s.size;
    s.forEach(v => { out += v % 13; });
  }
  return out;
}

function sortObjects(n) {
  let out = 0;
  for (let k = 0; k < n; k++) {
    const a = [];
    let seed = 1234567 + k;
    for (let i = 0; i < 300; i++) {
      seed = (seed * 1103515245 + 12345) & 0x7fffffff;
      a.push({ v: seed % 10000, i });
    }
    a.sort((x, y) => x.v - y.v || x.i - y.i);
    out += a[0].v + a[150].v + a[299].v;
  }
  return out;
}

function treeTraversal(n) {
  // Build a binary tree, walk it three ways.
  function build(depth, v) {
    if (depth === 0) return { v, left: null, right: null };
    return { v, left: build(depth - 1, v * 2 + 1), right: build(depth - 1, v * 2 + 2) };
  }
  function sum(node) {
    if (node === null) return 0;
    return node.v + sum(node.left) + sum(node.right);
  }
  let out = 0;
  for (let k = 0; k < n; k++) {
    const root = build(10, k % 7);
    out += sum(root) % 100000;
    // iterative stack walk
    const stack = [root];
    let count = 0;
    while (stack.length > 0) {
      const node = stack.pop();
      count++;
      if (node.left) stack.push(node.left);
      if (node.right) stack.push(node.right);
    }
    out += count;
  }
  return out;
}

function destructuringSpread(n) {
  let out = 0;
  const base = { a: 1, b: 2, c: 3, d: 4, e: 5 };
  for (let k = 0; k < n; k++) {
    const merged = { ...base, c: k % 10, f: 6 };
    const { a, c, f, ...rest } = merged;
    const arr = [a, c, f, ...Object.values(rest)];
    const [first, second, ...tail] = arr;
    out += first + second + tail.length + tail[0];
  }
  return out;
}

function closureHandlers(n) {
  // Event-handler style: many closures capturing state, dispatched by name.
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

function regexMatch(n) {
  const text = "user@example.com, admin@test.org, foo@bar.co.jp, invalid@, x@y.zz, hello world 123-4567";
  const re = /[\w.]+@[\w.]+\.\w+/g;
  let out = 0;
  for (let k = 0; k < n; k++) {
    const matches = text.match(re);
    out += matches.length + matches[0].length;
    const replaced = text.replace(/\d+/g, "#");
    out += replaced.length;
    const m = /(\d+)-(\d+)/.exec(text);
    out += m[1].length + m[2].length;
  }
  return out;
}

function numberFormat(n) {
  let out = 0;
  for (let k = 0; k < n; k++) {
    let s = "";
    for (let i = 0; i < 50; i++) {
      const v = i * 3.14159 + k * 0.001;
      s += v.toFixed(2) + "," + parseFloat((i * 1.25).toString()) + ";";
    }
    out += s.length;
    out += parseInt("12345", 10) % 97 + Number("67.5") % 13;
  }
  return out;
}

function templateLiteral(n) {
  let out = 0;
  for (let k = 0; k < n; k++) {
    const user = { name: "user" + k, age: 20 + (k % 50), city: "Tokyo" };
    let s = "";
    for (let i = 0; i < 50; i++) {
      s += `Hello ${user.name}, age ${user.age + i}, from ${user.city}! #${i}\n`;
    }
    out += s.length;
  }
  return out;
}

function promiseChain(n) {
  // Synchronous thenable-ish chain via Promise.resolve + microtask count
  // is async; instead model callback pipeline synchronously.
  let out = 0;
  function step(v, cb) { cb(v + 1); }
  for (let k = 0; k < n; k++) {
    let v = k;
    for (let i = 0; i < 100; i++) step(v, (x) => { v = x * 2 - 1; });
    out += v % 100003;
  }
  return out;
}

const cases = [
  ["jsonTransform", () => jsonTransform(2000)],
  ["stringProcess", () => stringProcess(20000)],
  ["arrayPipeline", () => arrayPipeline(5000)],
  ["classInstances", () => classInstances(5000)],
  ["mapSetOps", () => mapSetOps(3000)],
  ["sortObjects", () => sortObjects(2000)],
  ["treeTraversal", () => treeTraversal(300)],
  ["destructuringSpread", () => destructuringSpread(50000)],
  ["closureHandlers", () => closureHandlers(2000)],
  ["regexMatch", () => regexMatch(20000)],
  ["numberFormat", () => numberFormat(3000)],
  ["templateLiteral", () => templateLiteral(5000)],
  ["callbackPipeline", () => promiseChain(5000)],
];

let total = 0;
for (const [name, fn] of cases) {
  const start = Date.now();
  const result = fn();
  const ms = Date.now() - start;
  total += ms;
  console.log(name, ms, result);
}
console.log("TOTAL", total);
