// Functions get their bytecode when they are first called. That must not be visible.
var failures = 0;
function check(name, actual, expected) {
  if (String(actual) !== String(expected)) {
    failures++;
    console.log('FAIL', name, String(actual), String(expected));
  }
}
var junk = [];
function churn(n) {
  for (let i = 0; i < n; i++) junk[i % 100] = [i, { a: i }, 's' + i];
}
function thrown(f) {
  try { f(); } catch (e) { return e.constructor.name + ': ' + e.message; }
  return 'nothing';
}

// What can be seen without a call.
function plain(a, b, c = 1, ...rest) { return typeof this; }
check('length', plain.length, 2);
check('name', plain.name, 'plain');
check('source', plain.toString().slice(0, 14), 'function plain');
check('prototype', Object.getOwnPropertyNames(plain).join(), 'length,name,prototype');
check('strict this', (function () { 'use strict'; return this; })(), undefined);
var arrow = (x) => x, named = { m() {}, get g() { return 5; }, async am() {}, *gm() {} };
check('names', [arrow.name, named.m.name, named.am.name, named.gm.name].join(), 'arrow,m,am,gm');
check('not a constructor', thrown(() => new arrow()), 'TypeError: expected a constructor');
check('getter', named.g, 5);

// Arguments: too few, too many, defaults, and the arguments object.
function args(a, b = 2, c) { return [a, b, c, arguments.length].join('|'); }
check('args 0', args(), '|2||0');
check('args 1', args(1), '1|2||1');
function args2(a, b = 2, c) { return [a, b, c, arguments.length].join('|'); }
check('args 5', args2(1, undefined, 3, 4, 5), '1|2|3|5');
function sloppy(a) { arguments[0] = 9; return a; }
check('mapped', sloppy(1), 9);
function rest(a, ...r) { return r.length; }
check('rest', rest(1, 2, 3), 2);
check('apply', (function (a, b) { return this.v + a + b; }).apply({ v: 1 }, [2, 3]), 6);
check('bind', (function (a, b) { return this.v + a + b; }).bind({ v: 1 }, 2)(3), 6);

// Constructors need their body before the receiver exists.
function Point(x, y) { this.x = x; this.y = y; this.t = new.target === Point; }
var p = new Point(1, 2);
check('new', [p.x, p.y, p.t, p instanceof Point].join(), '1,2,true,true');
function Target() {}
check('Reflect.construct', Reflect.construct(function () { this.n = new.target.name; }, [], Target).n, 'Target');
class Base { #p = 3; f = 1; static s = 4; constructor(a) { this.a = a; this.nt = new.target.name; } get p() { return this.#p; } static st() { return this.s; } }
class Mid extends Base {}
class Derived extends Mid { constructor() { super(7); this.d = super.p; } m() { return super.p + this.f; } }
var d = new Derived();
check('class', [d.a, d.nt, d.d, d.m(), Derived.st(), Object.keys(d).join()].join(), '7,Derived,3,4,4,f,a,nt,d');
check('call class', thrown(() => Derived()), 'TypeError: cannot call class constructor');

// Closures of the same function before and after it is generated.
function counter() { let k = 0; return function next() { return ++k; }; }
var c1 = counter(), c2 = counter(), c3 = counter();
check('closures', [c1(), c1(), c2(), counter()(), c3()].join(), '1,2,1,1,1');
var many = [];
for (let i = 0; i < 300; i++) many.push(() => i);
check('many', many.reduce((sum, f) => sum + f(), 0), 44850);

// Generators and async functions.
function* gen(n) { try { while (n) yield n--; } finally { churn(10); } }
check('generator', [...gen(3)].join(), '3,2,1');
var order = [];
async function slow(x) { order.push(x); await null; order.push(x + 1); return x + 2; }
slow(1).then((v) => { order.push(v); check('async', order.join(), '1,2,3'); });

// Errors: positions, and an overflow in the call that generates.
function broken() {
  return null.property;
}
check('stack', /at broken \(.*:\d+:\d+\)/.test((() => { try { broken(); } catch (e) { return e.stack; } })()), true);
function caught() { try { return overflow(0); } catch (e) { return e.constructor.name; } }
function overflow(n) { return overflow(n + 1) + 1; }
check('overflow', caught(), 'RangeError');
var level = 0;
function first(n) { const f = [function (m) { return m ? first(m - 1) + 1 : 0; }]; return f[0](n); }
check('new closure at each level', first(300), 300);

// Collections between creation, generation, and use.
var strings = (function () {
  function has(list) { let set = new Set(list); return (x) => set.has(x); }
  return { line: has(['Line', 'CommentLine']), block: has(['Block', 'CommentBlock']), has };
})();
function lookups() { return [strings.line('CommentLine'), strings.block('Block'), strings.line('Block'), strings.has(['q'])('q')].join(); }
churn(300000);
check('after gc 1', lookups(), 'true,true,false,true');
churn(300000);
check('after gc 2', lookups(), 'true,true,false,true');
var holders = [];
for (let r = 0; r < 20; r++) {
  // Most of these die before they are called.
  holders[r % 3] = { f: function () { return r + strings.has([r])(r); }, g: (0, eval)('(function outer() { return function inner(a) { return a + ' + r + '; }; })') };
  churn(20000);
  check('holder', holders[r % 3].f(), r + 1);
  check('eval', holders[r % 3].g()(1), r + 1);
}
check('host names', typeof undefinedName + typeof junk, 'undefinedobject');

// Hot before and after.
function hot(n) { let s = 0; for (let i = 0; i < n; i++) s += helper(i); return s; }
function helper(i) { return i & 1 ? late(i) : i; }
function late(i) { return -i; }
check('hot', hot(100000), -50000);
var make = (i) => { const object = { v: i, get: () => i }; return object; };
var total = 0;
for (let i = 0; i < 5000; i++) { const o = make(i); if (i > 4000) total += o.get(); }
check('closures in hot code', total, 4495500 + 0);
check('sort', [3, 1, 2].sort((a, b) => a - b).map((x) => x * 2).join(), '2,4,6');
if (failures) throw new Error(failures + ' failures');
Promise.resolve().then(() => console.log(failures ? 'FAILED ' + failures : 'ok'));
