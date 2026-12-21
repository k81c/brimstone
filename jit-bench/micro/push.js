function f(n) { let s = 0; for (let i = 0; i < n; i++) { const a = []; s += a.push(i); s += a.push(i + 1); s += a[0] + a[1]; } return s; }
console.log(f(200000));
const a = [1,2];
for (let i = 0; i < 1000; i++) a.push(i);
console.log(a.length, a[1001]);
const frozen = Object.freeze([1]);
let r = "";
for (let i = 0; i < 1000; i++) { try { frozen.push(2); r = "pushed"; } catch (e) { r = e.constructor.name; } }
console.log(r, frozen.length);
const sealed = Object.seal([1]);
for (let i = 0; i < 1000; i++) { try { sealed.push(2); r = "pushed"; } catch (e) { r = e.constructor.name; } }
console.log(r, sealed.length);
const nw = [1]; Object.defineProperty(nw, "length", { writable: false });
for (let i = 0; i < 1000; i++) { try { nw.push(2); r = "pushed"; } catch (e) { r = e.constructor.name; } }
console.log(r, nw.length);
