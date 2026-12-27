// Synchronous callbackPipeline from realworld.js, with one change per case.
function original(n) {
  let out = 0;
  function step(v, cb) { cb(v + 1); }
  for (let k = 0; k < n; k++) {
    let v = k;
    for (let i = 0; i < 100; i++) step(v, (x) => { v = x * 2 - 1; });
    out += v % 100003;
  }
  return out;
}

function reuseCapture(n) {
  let out = 0;
  function step(v, cb) { cb(v + 1); }
  for (let k = 0; k < n; k++) {
    let v = k;
    const cb = (x) => { v = x * 2 - 1; };
    for (let i = 0; i < 100; i++) step(v, cb);
    out += v % 100003;
  }
  return out;
}

function noCapture(n) {
  let out = 0;
  function step(v, cb) { return cb(v + 1); }
  const cb = (x) => x * 2 - 1;
  for (let k = 0; k < n; k++) {
    let v = k;
    for (let i = 0; i < 100; i++) v = step(v, cb);
    out += v % 100003;
  }
  return out;
}

function direct(n) {
  let out = 0;
  for (let k = 0; k < n; k++) {
    let v = k;
    for (let i = 0; i < 100; i++) v = (v + 1) * 2 - 1;
    out += v % 100003;
  }
  return out;
}

let expected;
function run(name, fn) {
  const start = Date.now();
  const checksum = fn(5000);
  const ms = Date.now() - start;
  if (expected === undefined) expected = checksum;
  if (checksum !== expected) throw Error(name + " checksum mismatch");
  console.log(name, ms, checksum);
}
run("original", original);
run("reuseCapture", reuseCapture);
run("noCapture", noCapture);
run("direct", direct);
