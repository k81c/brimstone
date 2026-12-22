// Numeric-array kernels for elements-kind A/B. Prints name ms checksum.
function time(name, f) {
  f(); // warmup / JIT compile
  const start = Date.now();
  const result = f();
  console.log(name + " " + (Date.now() - start) + " " + result);
}
const smi = []; for (let i = 0; i < 1000; i++) smi.push(i);
const dbl = []; for (let i = 0; i < 1000; i++) dbl.push(i * 1.5);
const objs = []; for (let i = 0; i < 1000; i++) objs.push({ v: i });

time("smiSum", () => { let s = 0; for (let r = 0; r < 20000; r++) for (let i = 0; i < smi.length; i++) s += smi[i]; return s % 1000000007; });
time("dblSum", () => { let s = 0; for (let r = 0; r < 20000; r++) for (let i = 0; i < dbl.length; i++) s += dbl[i]; return s % 1000000007; });
time("smiStore", () => { const a = smi.slice(); for (let r = 0; r < 20000; r++) for (let i = 0; i < a.length; i++) a[i] = a[i] + 1; return a[999]; });
time("dblStore", () => { const a = dbl.slice(); for (let r = 0; r < 20000; r++) for (let i = 0; i < a.length; i++) a[i] = a[i] + 0.5; return a[999]; });
time("smiPushPop", () => { const a = []; let s = 0; for (let r = 0; r < 2000; r++) { for (let i = 0; i < 1000; i++) a.push(i); for (let i = 0; i < 1000; i++) s += a.pop(); } return s % 1000000007; });
time("dblPushPop", () => { const a = []; let s = 0; for (let r = 0; r < 2000; r++) { for (let i = 0; i < 1000; i++) a.push(i * 1.5); for (let i = 0; i < 1000; i++) s += a.pop(); } return s % 1000000007; });
time("objPushPop", () => { const a = []; let s = 0; for (let r = 0; r < 2000; r++) { for (let i = 0; i < 1000; i++) a.push(objs[i]); for (let i = 0; i < 1000; i++) s += a.pop().v; } return s % 1000000007; });
time("smiMap", () => { let s = 0; for (let r = 0; r < 5000; r++) { const b = smi.map(x => x * 2 + 1); s += b[999]; } return s; });
time("dblMap", () => { let s = 0; for (let r = 0; r < 5000; r++) { const b = dbl.map(x => x * 2 + 1); s += b[999]; } return s; });
time("smiFilterReduce", () => { let s = 0; for (let r = 0; r < 5000; r++) s += smi.filter(x => x % 3 === 0).reduce((acc, x) => acc + x, 0); return s % 1000000007; });
time("smiSortCmp", () => { let s = 0; for (let r = 0; r < 2000; r++) { const a = smi.slice().reverse(); a.sort((x, y) => x - y); s += a[0] + a[999]; } return s; });
time("dblSortCmp", () => { let s = 0; for (let r = 0; r < 2000; r++) { const a = dbl.slice().reverse(); a.sort((x, y) => x - y); s += a[0] + a[999]; } return s; });
time("smiSortDefault", () => { let s = 0; for (let r = 0; r < 2000; r++) { const a = smi.slice().reverse(); a.sort(); s += a[0] + a[999]; } return s; });
time("dblSortDefault", () => { let s = 0; for (let r = 0; r < 2000; r++) { const a = dbl.slice().reverse(); a.sort(); s += a[0] + a[999]; } return s; });
time("smiForOf", () => { let s = 0; for (let r = 0; r < 10000; r++) for (const v of smi) s += v; return s % 1000000007; });
time("dblForOf", () => { let s = 0; for (let r = 0; r < 10000; r++) for (const v of dbl) s += v; return s % 1000000007; });
time("smiLiteral", () => { let s = 0; for (let r = 0; r < 500000; r++) { const a = [1, 2, 3, 4, 5, 6, 7, 8]; s += a[7]; } return s; });
time("dblLiteral", () => { let s = 0; for (let r = 0; r < 500000; r++) { const a = [1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5, 8.5]; s += a[7]; } return s; });
time("gcLiveSmi", () => {
  const live = []; for (let i = 0; i < 200000; i++) live.push(i);
  let s = 0;
  for (let r = 0; r < 300; r++) { const junk = []; for (let i = 0; i < 2000; i++) junk.push({ i, s: "x" + i }); s += junk[1999].i; }
  return s + live[199999];
});
time("gcLiveDbl", () => {
  const live = []; for (let i = 0; i < 200000; i++) live.push(i * 0.5);
  let s = 0;
  for (let r = 0; r < 300; r++) { const junk = []; for (let i = 0; i < 2000; i++) junk.push({ i, s: "x" + i }); s += junk[1999].i; }
  return s + live[199999];
});
time("smiReverse", () => { let s = 0; for (let r = 0; r < 5000; r++) { const a = smi.slice(); a.reverse(); s += a[0]; } return s; });
time("dblReverse", () => { let s = 0; for (let r = 0; r < 5000; r++) { const a = dbl.slice(); a.reverse(); s += a[0]; } return s; });
time("smiIndexOf", () => { let s = 0; for (let r = 0; r < 20000; r++) s += smi.indexOf(999); return s; });
time("dblIncludes", () => { let s = 0; for (let r = 0; r < 20000; r++) s += dbl.includes(1498.5) ? 1 : 0; return s; });
time("smiJoin", () => { let s = 0; for (let r = 0; r < 2000; r++) s += smi.join(",").length; return s; });
time("dblJoin", () => { let s = 0; for (let r = 0; r < 2000; r++) s += dbl.join(",").length; return s; });
time("smiFill", () => { const a = smi.slice(); for (let r = 0; r < 20000; r++) a.fill(r % 100); return a[999]; });
time("dblFill", () => { const a = dbl.slice(); for (let r = 0; r < 20000; r++) a.fill(r % 100 + 0.5); return a[999]; });
time("smiCopyWithin", () => { const a = smi.slice(); for (let r = 0; r < 20000; r++) a.copyWithin(0, 500); return a[0] + a[999]; });
time("smiFlat", () => { let s = 0; for (let r = 0; r < 5000; r++) s += smi.flat()[999]; return s; });
