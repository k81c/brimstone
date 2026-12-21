function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
function eq(actual, expected, name) {
  check(name, JSON.stringify(actual) === JSON.stringify(expected));
}
const text = "user@example.com, admin@test.org, foo@bar.co.jp, invalid@, x@y.zz, hello world 123-4567";
function warm(fn, n) { let r; for (let i = 0; i < (n || 2000); i++) r = fn(); return r; }

// Global match, hoisted and literal, wrapper and direct.
const reG = /[\w.]+@[\w.]+\.\w+/g;
eq(warm(() => text.match(reG)), ["user@example.com", "admin@test.org", "foo@bar.co.jp", "x@y.zz"], "match g");
check("match g lastIndex", reG.lastIndex === 0);
eq(warm(() => text.match(/[\w.]+@[\w.]+\.\w+/g)), ["user@example.com", "admin@test.org", "foo@bar.co.jp", "x@y.zz"], "match g literal");
const matchW = s => s.match(/[\w.]+@[\w.]+\.\w+/g);
eq(warm(() => matchW(text)), ["user@example.com", "admin@test.org", "foo@bar.co.jp", "x@y.zz"], "match wrapper");
eq(warm(() => "aaa".match(/b/g)), null, "match g none");
eq(warm(() => "a1b2".match(/\d*/g)), ["", "1", "", "2", ""], "match g empty");
eq(warm(() => "a😀b".match(/./gu)), ["a", "😀", "b"], "match g unicode");

// Non-global match / exec with groups, named groups, indices.
const m1 = warm(() => /(\d+)-(\d+)/.exec(text));
eq([m1[0], m1[1], m1[2], m1.index, m1.input === text, m1.groups], ["123-4567", "123", "4567", 79, true, undefined], "exec groups");
const m2 = warm(() => text.match(/(?<a>\d+)-(?<b>\d+)/));
eq([m2[1], m2.groups.a, m2.groups.b], ["123", "123", "4567"], "match named");
const m3 = warm(() => /(?<a>\d+)-(\d+)/d.exec(text));
eq([m3.indices[0], m3.indices[1], m3.indices.groups.a], [[79, 87], [79, 82], [79, 82]], "exec indices");
eq(warm(() => /(x)|(y)/.exec("y").slice(1)), [undefined, "y"], "exec unmatched group");
eq(warm(() => /zzz/.exec(text)), null, "exec none");
const execW = s => /(\d+)-(\d+)/.exec(s);
eq(warm(() => execW(text))[2], "4567", "exec wrapper");
const testW = s => /\d+-\d+/.test(s);
eq(warm(() => testW(text)), true, "test wrapper non-literal");
const testLit = s => /ell/.test(s);
let testSum = 0;
for (let i = 0; i < 20000; i++) testSum += testLit("hello") ? 1 : 0;
eq(testSum, 20000, "test literal wrapper hot");

// lastIndex semantics: global/sticky exec and test.
const reExec = /\d+/g;
const seq = [];
for (let i = 0; i < 2000; i++) {
  reExec.lastIndex = 0;
  seq.length = 0;
  let mm;
  while ((mm = reExec.exec("a1 b22 c333")) !== null) seq.push(mm[0] + "@" + reExec.lastIndex);
}
eq(seq, ["1@2", "22@6", "333@11"], "exec g sequence");
check("exec g reset", reExec.lastIndex === 0);
const reSticky = /\d+/y;
reSticky.lastIndex = 1;
eq(warm(() => { reSticky.lastIndex = 1; return reSticky.test("a123"); }), true, "test sticky");
check("test sticky lastIndex", reSticky.lastIndex === 4);
reSticky.lastIndex = 0;
eq(reSticky.test("a123"), false, "test sticky fail");
check("test sticky reset", reSticky.lastIndex === 0);
const reSearch = /\d+/g;
reSearch.lastIndex = 5;
eq(warm(() => text.search(reSearch)), 79, "search g");
check("search lastIndex preserved", reSearch.lastIndex === 5);
eq(warm(() => text.search(/\d+-\d+/)), 79, "search literal");

// Replace non-literal, $-free; $ patterns and function go generic.
eq(warm(() => text.replace(/\d+/g, "#")), text.replace(/\d+/g, "#"), "replace digits");
eq(warm(() => "a1b22".replace(/\d+/g, "#")), "a#b#", "replace digits 2");
eq(warm(() => "a1b22".replace(/\d+/, "#")), "a#b22", "replace first");
eq(warm(() => "a1b22".replaceAll(/\d+/g, "#")), "a#b#", "replaceAll");
eq(warm(() => "abc".replace(/(b)/, "[$1]")), "a[b]c", "replace dollar generic");
eq(warm(() => "abc".replace(/b/, () => "B")), "aBc", "replace function generic");
const reRepl = /\d+/g;
reRepl.lastIndex = 3;
eq(warm(() => "a1b2".replace(reRepl, "#")), "a#b#", "replace g lastIndex in");
check("replace g lastIndex out", reRepl.lastIndex === 0);
let threw = false;
try { "abc".replaceAll(/b/, "B"); } catch (e) { threw = e instanceof TypeError; }
check("replaceAll non-global throws", threw);

// Overrides and subclass after warmup.
const origMatch = RegExp.prototype[Symbol.match];
RegExp.prototype[Symbol.match] = function (s) { return ["overridden"]; };
eq(text.match(reG), ["overridden"], "Symbol.match override");
RegExp.prototype[Symbol.match] = origMatch;
eq(warm(() => text.match(reG), 50).length, 4, "Symbol.match restored");
const origExec = RegExp.prototype.exec;
RegExp.prototype.exec = function (s) { return ["exec-override"]; };
eq(/x/.exec("x")[0], "exec-override", "exec override");
RegExp.prototype.exec = origExec;
class MyRe extends RegExp {}
eq(warm(() => text.match(new MyRe("\\d+", "g"))), ["123", "4567"], "subclass match");
const ownExec = /\d+/;
ownExec.exec = () => ["own"];
eq(text.match(ownExec), ["own"], "own exec");

// Coercion goes generic.
eq(warm(() => text.match("\\d+")), ["123"], "match string arg");
eq(warm(() => /\d+/.exec(12345))[0], "12345", "exec number arg");
let typeThrew = false;
try { RegExp.prototype.exec.call({}, "x"); } catch (e) { typeThrew = e instanceof TypeError; }
check("exec wrong receiver throws", typeThrew);

console.log("all ok");
