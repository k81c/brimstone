// for-in enumeration micros: named (shape-cached), proto chain, indexed/array, deletion.
function timeit(name, fn, reps) {
  fn(); // warm
  let best = 1e18, out;
  for (let r = 0; r < reps; r++) {
    const t0 = Date.now();
    out = fn();
    const dt = Date.now() - t0;
    if (dt < best) best = dt;
  }
  console.log(name, best, out);
}

const obj8 = {a:1,b:2,c:3,d:4,e:5,f:6,g:7,h:8};
timeit("forinNamed8", () => {
  let s = 0;
  for (let i = 0; i < 200000; i++) for (const k in obj8) s += k.length + obj8[k];
  return s;
}, 5);

function Ctor() { this.x = 1; this.y = 2; this.z = 3; this.w = 4; }
Ctor.prototype.p = 10; Ctor.prototype.q = 20;
const insts = [];
for (let i = 0; i < 1000; i++) insts.push(new Ctor());
timeit("forinProto", () => {
  let s = 0;
  for (let i = 0; i < 200; i++) for (const o of insts) for (const k in o) s += o[k];
  return s;
}, 5);

const arr = [];
for (let i = 0; i < 100; i++) arr.push(i);
arr.extra = 7;
timeit("forinArray100", () => {
  let s = 0;
  for (let i = 0; i < 50000; i++) for (const k in arr) s += k.length;
  return s;
}, 5);

const mixed = {0:"a",1:"b",name:"n",2:"c",other:"o"};
timeit("forinMixed", () => {
  let s = 0;
  for (let i = 0; i < 200000; i++) for (const k in mixed) s += k.length;
  return s;
}, 5);

const many = {};
for (let i = 0; i < 40; i++) many["key" + i] = i;
timeit("forinNamed40", () => {
  let s = 0;
  for (let i = 0; i < 50000; i++) for (const k in many) s += many[k];
  return s;
}, 5);

// Fresh objects same shape each time (cache keyed by shape, not identity)
timeit("forinFresh", () => {
  let s = 0;
  for (let i = 0; i < 200000; i++) {
    const o = {a:i,b:2,c:3,d:4};
    for (const k in o) s += o[k];
  }
  return s;
}, 5);
