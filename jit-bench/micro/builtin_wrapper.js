// Arrow-wrapper short leaves: builtin call inside a wrapper that
// never compiles as a function; InlinePlan BuiltinCall should
// reach the builtin fast paths from the hot caller / fusion.
const words = ["alpha","beta","gamma","delta","epsilon","zeta","eta","theta"];
const joinW = w => words.join("-");
const replaceW = s => s.replace(/O/g, "0");
const splitW = s => s.split(" ");
const m = new Map(); for (let i=0;i<100;i++) m.set("k"+i, i);
const key = "k42";
const getW = mm => mm.get(key);
const setW = mm => mm.set(key, 42);
const st = new Set(); for (let i=0;i<100;i++) st.add(i);
const addW = ss => ss.add(42);
const pushW = a => a.push(1);
const upperW = s => s.toUpperCase();
const charW = s => s.charCodeAt(1);
function run(name, body) {
  const t0 = Date.now(); const s = body();
  console.log(name, Date.now() - t0, s);
}
run("joinWrapper", () => { let s=0; for(let i=0;i<200000;i++) s+=joinW(words).length; return s; });
run("joinCallback", () => { let s=0; const src=[words,words,words,words]; for(let i=0;i<200000;i++) s+=src.map(a=>a.join("-"))[0].length; return s; });
run("replaceWrapper", () => { let s=0; for(let i=0;i<200000;i++) s+=replaceW("FOO BOO COO DOO").length; return s; });
run("splitWrapper", () => { let s=0; for(let i=0;i<200000;i++) s+=splitW("a b c d e f g h").length; return s; });
run("mapGetWrapper", () => { let s=0; for(let i=0;i<200000;i++) s+=getW(m); return s; });
run("mapSetWrapper", () => { let s=0; for(let i=0;i<200000;i++) s+=setW(m).size; return s; });
run("setAddWrapper", () => { let s=0; for(let i=0;i<200000;i++) s+=addW(st).size; return s; });
run("pushWrapper", () => { let s=0; for(let i=0;i<200000;i++){ const a=[1,2,3]; s+=pushW(a);} return s; });
run("upperWrapper", () => { let s=0; for(let i=0;i<200000;i++) s+=upperW("hello world").length; return s; });
run("charWrapper", () => { let s=0; for(let i=0;i<200000;i++) s+=charW("hello"); return s; });
run("replaceCallback", () => { let s=0; const src=["FOO","BOO","COO","DOO"]; for(let i=0;i<200000;i++) s+=src.map(x=>x.replace(/O/g,"0"))[0].length; return s; });
run("mapGetCallback", () => { let s=0; const src=[m,m,m,m]; for(let i=0;i<200000;i++) s+=src.map(mm=>mm.get(key))[0]; return s; });
