let fails = 0;
function eq(actual, expected, name) {
  const a = JSON.stringify(actual), e = JSON.stringify(expected);
  if (a !== e) { console.log("FAIL", name, a, "!=", e); fails++; }
}
function check(cond, name) { if (!cond) { console.log("FAIL", name); fails++; } }
// Each wrapper is called from its own hot loop so its InlinePlan matures.
const words = ["alpha", "beta", "gamma"];
const joinW = w => words.join("-");
const joinArg = a => a.join("-");
const replaceW = s => s.replace(/O/g, "0");
const replaceStr = s => s.replace("O", "0");
const splitW = s => s.split(" ");
const key = "k42";
const getW = m => m.get(key);
const setW = m => m.set(key, 42);
const hasW = c => c.has(key);
const delW = c => c.delete(key);
const addW = s => s.add(42);
const pushW = a => a.push(1);
const upperW = s => s.toUpperCase();
const charW = s => s.charCodeAt(1);
const testW = r => r.test("hello");
const testLit = s => /ell/.test(s);
const searchW = s => s.search(/l+/);
function warm(fn, arg, n) { let r; for (let i = 0; i < (n || 2000); i++) r = fn(arg); return r; }

eq(warm(joinW, words), "alpha-beta-gamma", "join scope");
eq(warm(joinArg, ["a", "b"]), "a-b", "join arg");
eq(warm(joinArg, [1, null, 3]), "1--3", "join prims");
eq(warm(joinArg, [1, , 3]), "1--3", "join hole");
eq(warm(joinArg, [{ toString() { return "OBJ"; } }, "x"]), "OBJ-x", "join obj");
eq(warm(replaceW, "FOO BOO"), "F00 B00", "replace compiled global");
eq(warm(replaceStr, "FOO"), "F0O", "replace string first only");
eq(warm(splitW, "a b c"), ["a", "b", "c"], "split");
const m = new Map([["k42", 7]]);
eq(warm(getW, m), 7, "map get");
eq(warm(setW, m).get("k42"), 42, "map set");
eq(warm(hasW, m), true, "map has");
const st = new Set(["k42", 42]);
eq(warm(hasW, st), true, "set has");
eq(warm(addW, st).size, 2, "set add existing");
const st2 = new Set();
for (let i = 0; i < 2000; i++) addW(st2);
eq(st2.size, 1, "set add new");
const m2 = new Map();
for (let i = 0; i < 2000; i++) setW(m2);
eq(m2.get("k42"), 42, "map set new");
let delOk = true;
for (let i = 0; i < 2000; i++) { m.set("k42", 1); if (!delW(m)) delOk = false; }
check(delOk, "map delete");
eq(delW(m), false, "map delete again");
let delSetOk = true;
for (let i = 0; i < 2000; i++) { st.add("k42"); if (!delW(st)) delSetOk = false; }
check(delSetOk, "set delete");
const arr = [1, 2, 3];
let pushed; for (let i = 0; i < 2000; i++) { const a = [1, 2, 3]; pushed = pushW(a); if (a.length !== 4 || a[3] !== 1) fails++; }
eq(pushed, 4, "push");
eq(warm(upperW, "hello"), "HELLO", "upper ordinary");
eq(warm(charW, "hello"), 101, "charCodeAt");
eq(warm(testW, /ell/), true, "test arg");
eq(warm(testLit, "hello"), true, "test literal");
eq(warm(searchW, "hello"), 2, "search literal");

// Fusion callbacks with builtin calls.
eq([words, words].map(a => a.join("-")), ["alpha-beta-gamma", "alpha-beta-gamma"], "fusion join");
let cbSum = 0;
for (let i = 0; i < 2000; i++) cbSum += ["FOO", "BOO"].map(s => s.replace(/O/g, "0"))[0].length;
eq(cbSum, 6000, "fusion replace");
const mm = new Map([["k42", 5]]);
let getSum = 0;
for (let i = 0; i < 2000; i++) getSum += [mm, mm].map(x => x.get(key))[0];
eq(getSum, 10000, "fusion map get");

// Override after plan matures: identity validation must miss.
const origJoin = Array.prototype.join;
Array.prototype.join = function () { return "joined!"; };
eq(warm(joinArg, ["a", "b"], 50), "joined!", "join override");
Array.prototype.join = origJoin;
eq(warm(joinArg, ["a", "b"], 50), "a-b", "join restored");
const origGet = Map.prototype.get;
Map.prototype.get = function () { return "got!"; };
eq(warm(getW, mm, 50), "got!", "map get override");
Map.prototype.get = origGet;
eq(warm(getW, mm, 50), 5, "map get restored");
const origUpper = String.prototype.toUpperCase;
String.prototype.toUpperCase = function () { return "UP!"; };
eq(warm(upperW, "hello", 50), "UP!", "upper override");
String.prototype.toUpperCase = origUpper;
eq(warm(upperW, "hello", 50), "HELLO", "upper restored");

// Own property / subclass / wrong receiver.
const ownJoin = ["a", "b"]; ownJoin.join = () => "own!";
eq(warm(joinArg, ownJoin, 50), "own!", "join own prop");
class MyArr extends Array {}
eq(warm(joinArg, MyArr.from(["x", "y"]), 50), "x-y", "join subclass");
class MyMap extends Map {}
const subMap = new MyMap([["k42", 9]]);
eq(warm(getW, subMap, 50), 9, "map subclass");
const fakeMap = { get(k) { return "fake:" + k; } };
eq(warm(getW, fakeMap, 50), "fake:k42", "get fake receiver");
let threw = null;
try { warm(getW, 42, 50); } catch (e) { threw = e; }
check(threw instanceof TypeError, "get wrong receiver throws");
threw = null;
const sentinel = new Error("sentinel");
const evil = { get() { throw sentinel; } };
try { warm(getW, evil, 50); } catch (e) { threw = e; }
check(threw === sentinel, "exception identity");

// Polymorphic wrapper call site: two closures alternate.
const polyA = a => a.join("-");
const polyB = a => a.join("+");
let polySum = "";
for (let i = 0; i < 2000; i++) polySum = (i % 2 ? polyA : polyB)(["a", "b"]);
eq(polySum, "a-b", "polymorphic wrapper");

// Sticky/global test lastIndex semantics via generic miss.
const reG = /l/g;
const testResults = [];
for (let i = 0; i < 2000; i++) testResults.push(testW(reG));
check(testResults[0] === true && testResults[1] === true && testResults[2] === false,
      "test global lastIndex");
const reY = /h/y;
eq(testW(reY), true, "test sticky");

// Getter for method must run exactly once per call on miss path.
let getterCalls = 0;
const getterObj = {};
Object.defineProperty(getterObj, "get", { get() { getterCalls++; return () => "via getter"; } });
eq(warm(getW, getterObj, 50), "via getter", "getter method");
eq(getterCalls, 50, "getter once per call");

console.log(fails === 0 ? "all ok" : fails + " FAILS");
