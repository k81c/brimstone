// Semantics of short predicate calls under value, method and holder changes.
function check(ok, label) {
  if (!ok) throw Error(label);
}
let threshold = 3;
function below(x) { return x < threshold; }
function above(x) { return x > threshold; }
function callPredicate(o, x) { return o.test(x); }
const a = { test: below };
const b = { test: above };
for (let i = 0; i < 5000; i++) check(callPredicate(a, 2), "warm");
a.test = above;
check(!callPredicate(a, 2) && callPredicate(b, 4), "replace method");
threshold = 5;
check(!callPredicate(b, 4), "changed global");
a.test = below;
check(callPredicate(a, 4), "restored method");

let events = "";
const sentinel = {};
let fail = false;
const proto = {};
Object.defineProperty(proto, "test", {
  configurable: true,
  get() {
    events += "g";
    if (fail) throw sentinel;
    return function (x) {
      events += "c";
      check(this === receiver, "receiver");
      return x < threshold;
    };
  }
});
const receiver = Object.create(proto);
function argument() { events += "a"; return 4; }
function observed(o) { return o.test(argument()); }
events = "";
check(observed(receiver) && events === "gac", "getter order " + events);
fail = true;
events = "";
let caught;
try { observed(receiver); } catch (e) { caught = e; }
check(caught === sentinel && events === "g", "getter throw " + events);
fail = false;
Object.defineProperty(proto, "test", {
  configurable: true,
  value: function (x) { events += "t"; throw sentinel; }
});
events = "";
caught = null;
try { observed(receiver); } catch (e) { caught = e; }
check(caught === sentinel && events === "at", "method throw " + events);
Object.defineProperty(receiver, "test", {
  value: function (x) { events += "r"; return x === threshold; }
});
events = "";
check(!observed(receiver) && events === "ar", "own method " + events);
// The same hot call site must observe the live global values, receiver
// properties and method. Loose equality may call user code on a miss.
var mask = 4;
var suspended = 2;
function Node(state) { this.state = state; }
function blocked() { return (this.state & mask) != 0 || this.state == suspended; }
Node.prototype.blocked = blocked;
function countBlocked(node, n) {
  let hits = 0;
  for (let i = 0; i < n; i++) if (node.blocked()) hits++;
  return hits;
}
const node = new Node(2);
check(countBlocked(node, 20000) === 20000, "warm predicate");
suspended = 1;
check(countBlocked(node, 2000) === 0, "changed global equality");
mask = 2;
check(countBlocked(node, 2000) === 2000, "changed global mask");
mask = 4;
suspended = "2";
check(countBlocked(node, 2000) === 2000, "coercing equality");
suspended = { valueOf() { events += "v"; return 2; } };
events = "";
check(countBlocked(node, 3) === 3 && events === "vvv", "valueOf once");
node.state = 4;
check(countBlocked(node, 3) === 3 && events === "vvv", "short circuit");
node.state = 2;
suspended = 2;
Node.prototype.blocked = function () { return false; };
check(countBlocked(node, 200) === 0, "changed holder value");
Node.prototype.blocked = blocked;
check(countBlocked(node, 2000) === 2000, "restored holder");
events = "";
Object.defineProperty(node, "state", {
  get() { events += "s"; if (events.length === 2) throw sentinel; return 2; }
});
caught = null;
try { countBlocked(node, 100); } catch (e) { caught = e; }
check(caught === sentinel && events === "ss", "getter not replayed");
// A second edge into a branch can carry the original, non-boolean value.
function choose() { return (this.override || this.state == suspended) ? 7 : 9; }
const choice = {state: 1, override: false, choose};
function sumChoices(o, n) {
  let sum = 0;
  for (let i = 0; i < n; i++) sum += o.choose();
  return sum;
}
check(sumChoices(choice, 10000) === 90000, "comparison fallthrough");
choice.override = 0.125;
check(sumChoices(choice, 1000) === 7000, "non-boolean join");
choice.override = "";
check(sumChoices(choice, 1000) === 9000, "empty string");
choice.override = 0;
choice.state = -0;
suspended = 0;
check(sumChoices(choice, 1000) === 7000, "negative zero");
choice.state = NaN;
suspended = NaN;
check(sumChoices(choice, 1000) === 9000, "NaN");
if (typeof console !== "undefined") console.log("predicate_correct OK");
