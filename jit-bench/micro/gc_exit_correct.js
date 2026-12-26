// Every operation below runs in a dedicated JIT helper that can allocate. Each
// loop also reads a global and a property through addresses patched into the
// running body. When the helper collects, those addresses are stale, so the
// body has to exit after the operation. Run with a small heap (4MB) so that
// collections happen inside native segments.
globalThis.G = { x: 7 };
let fails = 0;
function expect(ok, message) { if (!ok && fails++ < 20) console.log("FAIL", message); }
const subject = "xab".repeat(1000), short = "xab".repeat(60), csv = "ab,cd,ef,".repeat(100), list = csv.split(",");
const numbers = Array.from({ length: 600 }, (_, i) => i), tail = " and a tail that is long enough to keep every result a fresh string";
const regexp = new RegExp("x(a+)b", "g"), first = new RegExp("(a+)(b)");
// Each operation leaves a string or a number in t; want computes the same value
// without the dedicated helper.
const paths = {
  literal: ['t = subject.replace("x", "y").length;', () => 3000],
  regexp: ['t = short.replace(regexp, "yy").length;', () => 120],
  exec: ['t = first.exec(tail + "aab" + i)[0];', () => "aab"],
  split: ['t = csv.split(",").length;', () => 301],
  join: ['t = list.join("-").length;', () => 900],
  entries: ['t = Object.keys(point).length;', () => 3],
  fixed: ['t = (i * 1.37).toFixed(12);', i => Reflect.apply(Number.prototype.toFixed, i * 1.37, [12])],
  string: ['t = String(i * 1.37);', i => Reflect.apply(String, null, [i * 1.37])],
  mapset: ['if ((i & 8191) === 0) m = new Map(); t = m.set(i, i) === m;', () => true],
  setadd: ['if ((i & 8191) === 0) m = new Set(); t = m.add(i) === m;', () => true],
  add: ['t = tail + i;', i => [tail, i].join("")],
  chain: ['t = "a" + i + tail;', i => ["a", i, tail].join("")],
  template: ['t = `${i * 1.37}`;', i => Reflect.apply(String, null, [i * 1.37])],
  slice: ['t = csv.slice(1, 800).length;', () => 799],
  // Inlined bodies whose own helper collects: getters, f.call and f.apply.
  getter: ['t = holder.upper.length;', () => 640],
  call: ['t = upper.call(holder).length;', () => 640],
  apply: ['t = upper.apply(holder, args).length;', () => 640],
  private: ['t = holder.hidden().length;', () => 640],
  map: ['t = numbers.map(v => v + 1).length;', () => 600],
  // An empty array finishes without a callback, whose address guard would miss.
  empty: ['t = none.filter(keep).length;', () => 0],
  filter: ['t = numbers.filter(v => v > 9).length;', () => 590],
};
class Holder {
  text = "abcdefgh".repeat(80);
  get upper() { return this.text.toUpperCase(); }
  get #upper() { return this.text.toUpperCase(); }
  hidden() { return this.#upper; }
}
const holder = new Holder();
function upper() { return this.text.toUpperCase(); }
const counts = { regexp: 30000, empty: 90000, string: 100000, fixed: 100000, template: 100000, mapset: 200000, setadd: 200000, exec: 20000, split: 1500, join: 4000, map: 3000, filter: 3000, literal: 6000, slice: 9000 };
for (const name in paths) {
  const [body, want] = paths[name];
  const run = new Function("n", "want", "none", "keep", "subject", "short", "csv", "list", "numbers", "tail", "regexp", "first", "point", "holder", "upper", "args",
    `let t, m, bad = 0;
     for (let i = 0; i < n; i++) {
       ${body}
       if (G.x !== 7 || point.b !== 2) bad++;
       if ((i & 63) === 0 && t !== want(i)) bad++;
     }
     return bad;`);
  const bad = run(counts[name] || 60000, want, [], v => v > 9, subject, short, csv, list, numbers, tail, regexp, first, { a: 1, b: 2, c: 3 }, holder, upper, []);
  expect(bad === 0, name + " " + bad);
}
// Map and Set iteration allocates one pair per step.
function pairs(collection) {
  let sum = 0;
  for (const entry of collection) {
    sum += entry[0] + entry[1];
    if (G.x !== 7) sum = NaN;
  }
  return sum;
}
const many = Array.from({ length: 8000 }, (_, i) => i);
for (let round = 0; round < 12; round++) {
  expect(pairs(new Map(many.map(i => [i, i]))) === 8000 * 7999, "map pairs");
  expect(pairs(new Set(many).entries()) === 8000 * 7999, "set pairs");
}
// Fresh keys are interned on their first use, both when reading and writing.
let serial = 0;
function read(keys, object) {
  let missing = 0;
  for (let i = 0; i < keys.length; i++) {
    if (object[keys[i]] === undefined) missing++;
    if (G.x !== 7) missing = NaN;
  }
  return missing;
}
function write(keys, objects) {
  let done = 0;
  for (let i = 0; i < keys.length; i++) {
    objects[i & 15][keys[i]] = i;
    if (G.x === 7) done++;
  }
  return done;
}
// Slices are not interned yet. Reads collect when the intern table grows.
for (let round = 0; round < 40; round++) {
  const keys = [];
  for (let i = 0; i < 3000; i++) keys.push(("k" + serial++ + "zz").slice(0, -1));
  expect(read(keys, {}) === 3000, "read keys");
}
// Writes also add a shape. New parent shapes keep them below the transition
// limit.
for (let round = 0; round < 40; round++) {
  const keys = [], objects = [];
  for (let i = 0; i < 800; i++) keys.push(("w" + serial++ + "____________").slice(0, 12));
  for (let i = 0; i < 16; i++) objects.push({ ["b" + round + "_" + i]: 1, c: 1 });
  expect(write(keys, objects) === 800, "write keys");
  expect(keys.every((key, i) => objects[i & 15][key] === i), "written values");
}
if (fails) throw Error("gc_exit_correct: " + fails + " failures");
console.log("gc_exit_correct OK");
