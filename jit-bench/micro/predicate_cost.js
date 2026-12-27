// Same receivers and branch at each iteration. The non-SMI cases exercise
// repeated misses when an equality comparison would require coercion.
var mask = 4, suspended = 2;
function State(value) { this.value = value; }
State.prototype.blocked = function () {
  return (this.value & mask) != 0 || this.value == suspended;
};
State.prototype.absent = function () { return this.value == null; };
function numeric(xs, n) {
  let hits = 0;
  for (let i = 0; i < n; i++) if (xs[i & 3].blocked()) hits++;
  return hits;
}
function nullable(xs, n) {
  let hits = 0;
  for (let i = 0; i < n; i++) if (xs[i & 3].absent()) hits++;
  return hits;
}
function measure(name, fn, xs) {
  const n = 500000;
  fn(xs, 10000);
  const start = Date.now();
  const hits = fn(xs, n);
  if (hits !== n / 2) throw Error(name + " unexpected count " + hits);
  console.log(name, Date.now() - start, hits);
}
const values = [new State(4), new State(1), new State(2), new State(3)];
measure("numeric", numeric, values);
suspended = "2";
measure("coercing", numeric, values);
suspended = 2;
measure("restored", numeric, values);
measure("nullable", nullable, [new State(null), new State(1), new State(undefined), new State(3)]);
