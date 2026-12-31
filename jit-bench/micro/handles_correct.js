// Runtime functions that call back or iterate have a handle scope for each step. Values must
// not get lost with it, also if a callback throws or a collection runs.
var N = 97, junk, failures = [];
function churn() { for (let i = 0; i < 60; i++) junk = [i, { a: i }, 's' + i]; }
function check(name, actual, expected) { if (String(actual) !== String(expected)) failures.push(name + ': ' + actual); }
function numbers() { return Array.from({ length: N }, (_, i) => (i * 79) % N); }
function like() { const o = { length: N }; numbers().forEach((x, i) => { o[i] = x; }); return o; }
function visible(f) { return (...a) => { churn(); return f(...a); }; }
const P = Array.prototype, sum = (N * (N - 1)) / 2;
for (const make of [numbers, like, () => new Float64Array(numbers())]) {
  const kind = make().constructor.name, call = (m, ...a) => P[m].call(make(), ...a);
  check(kind + ' map', call('map', visible((x) => 's' + x)).length, N);
  check(kind + ' filter', call('filter', visible((x) => x > 90)).join(), numbers().filter((x) => x > 90).join());
  check(kind + ' some', call('some', visible((x) => x === 50)), true);
  check(kind + ' every', call('every', visible((x) => x < N)), true);
  check(kind + ' find', call('find', visible((x) => x === 50)), 50);
  check(kind + ' findLastIndex', make()[call('findLastIndex', visible((x) => x === 7))], 7);
  check(kind + ' reduce', call('reduce', visible((a, x) => a + ',' + x), 's').length, call('join').length + 2);
  check(kind + ' reduceRight', call('reduceRight', visible((a, x) => [a[0] + x]), [0])[0], sum);
  check(kind + ' flatMap', call('flatMap', visible((x) => [x, [x]])).length, 2 * N);
  check(kind + ' sort', P.join.call(call('sort', visible((a, b) => a - b))), numbers().map((_, i) => i).join());
  check(kind + ' indexOf', [call('indexOf', 79), call('lastIndexOf', 79), call('includes', 79)].join(), '1,1,true');
  let thrown = [];
  for (const method of ['forEach', 'map', 'filter', 'every', 'some', 'find', 'reduce', 'sort']) {
    let n = 0;
    try { call(method, visible((x) => { if (n++ === 40) throw new Error(method + n); return method === 'every' ? true : 0; })); } catch (e) { churn(); thrown.push(e.message); }
  }
  check(kind + ' throws', thrown.join(), 'forEach41,map41,filter41,every41,some41,find41,reduce41,sort41');
}
let closed = 0;
function* generator() { try { for (const x of numbers()) { churn(); yield x; } } finally { churn(); closed++; } }
check('Set', new Set(generator()).size, N);
check('Map', new Map(Array.from(generator(), (x) => [x, 'v' + x])).get(50), 'v50');
check('from throws', (() => { try { Array.from(generator(), visible((x) => { if (x === 50) throw new Error('at' + x); })); } catch (e) { churn(); return e.message; } })(), 'at50');
check('helpers', [generator().find((x) => x === 50), generator().some((x) => x === 5), generator().every((x) => x < 20), generator().reduce((a, x) => a + x)].join(), [50, true, false, sum].join());
check('lazy', generator().map((x) => 's' + x).filter((x) => x !== 's0').drop(90).toArray().length, 6);
check('closed', closed, 8);
check('typed from', new Uint8Array(generator()).length + Float64Array.from(generator(), visible((x) => x + 1))[0], N + 1);
check('groupBy', Object.keys(Object.groupBy(generator(), visible((x) => 'g' + (x % 10)))).length, 10);
check('set methods', [new Set([1, 200]).union(new Map(numbers().map((x) => [x, x]))).size, new Set(numbers()).isSupersetOf(new Set([1, 2])), new Set([1]).isDisjointFrom(new Map([[1, 1]]))].join(), '98,true,false');
const text = 'a1b2'.repeat(N);
check('replace', text.replace(/([a-z])(\d)/g, visible((m, x, y) => y + x)), '1a2b'.repeat(N));
check('replaceAll', text.replaceAll('b2', visible((m) => m.toUpperCase())), 'a1B2'.repeat(N));
check('replace $', text.replace(/([a-z])(\d)/g, '$2$1'), '1a2b'.repeat(N));
check('split', [text.split(/\d/).length, text.split(/(\d)/, 3).join(), 'abc'.split(/(?:)/).join('-')].join(), 2 * N + 1 + ',a,1,b,a-b-c');
check('match', text.match(/[a-z]/g).join(''), 'ab'.repeat(N));
const object = Object.fromEntries(numbers().map((x) => ['k' + x, { x }]));
check('object', [Object.values(object).length, Object.entries(object)[1][1].x, Object.keys(Object.assign({}, object)).length, Object.isFrozen(Object.freeze(object))].join(), '97,79,97,true');
check('JSON', JSON.stringify(JSON.parse(JSON.stringify(object), visible((k, v) => (typeof v === 'number' ? v + 1 : v))), visible((k, v) => v)).length, JSON.stringify(object, (k, v) => (typeof v === 'number' ? v + 1 : v)).length);
// Strings that all code shares are not used as accumulators.
check('shared strings', ''.length + [].join() + [1, 2].toLocaleString() + new Uint8Array([1, 2]).join() + new Uint8Array([3]).toLocaleString() + ''.length, '01,21,230');
Promise.all(numbers().map((x) => ({ then(f) { churn(); f(x); } }))).then((v) => { if (v.reduce((a, x) => a + x) !== sum) throw new Error('Promise.all'); });
if (failures.length) throw new Error(failures.join('\n'));
