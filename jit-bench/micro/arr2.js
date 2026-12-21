function arraySum(n) { const a = []; for (let i = 0; i < 1000; i++) a.push(i); let s = 0; for (let r = 0; r < n; r++) { let t = 0; for (let i = 0; i < 1000; i++) t += a[i]; s += t; } return s; }
console.log(arraySum(3000));
