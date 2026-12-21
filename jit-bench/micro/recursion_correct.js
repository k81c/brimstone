function fib(n){return n<2?n:fib(n-1)+fib(n-2);}
function build(d,v){if(d===0)return{v,left:null,right:null};return{v,left:build(d-1,v*2+1),right:build(d-1,v*2+2)};}
function sum(node){if(node===null)return 0;return node.v+sum(node.left)+sum(node.right);}
function tail(n,acc){return n===0?acc:tail(n-1,acc+n);}
function isEven(n){return n===0?true:isOdd(n-1);}
function isOdd(n){return n===0?false:isEven(n-1);}
let ok=true; const ck=(name,a,b)=>{if(a!==b){ok=false;console.log("FAIL",name,a,b);}};
for(let k=0;k<50;k++) ck("fib",fib(20),6765);
ck("fib-double",fib(10.5),fib(10.5));
ck("fib-neg",fib(-3),-3);
const r=build(12,1);
for(let k=0;k<50;k++) ck("sum",sum(r),sum(r));
ck("sum-null",sum(null),0);
ck("sum-shape",sum({v:1,left:{v:2,left:null,right:null},right:null}),3);
for(let k=0;k<50;k++) ck("tail",tail(1000,0),500500);
ck("mutual",isEven(1000),true);
// identity change: reassign global fib after warmup
const orig=fib; fib=function(n){return 42;};
ck("reassigned",orig(10),84);
fib=orig; ck("restored",fib(15),610);
// deep recursion: must throw RangeError eventually, not crash
let threw=false; try{ tail(1000000,0); }catch(e){ threw = e instanceof RangeError; }
ck("deep-throws",threw,true);
// exception inside recursive-ish pure body via getter shape change
function walk(n){ if(n===null) return 0; return n.v + walk(n.left); }
const w={v:1,left:{v:2,left:null}};
for(let k=0;k<50;k++) ck("walk",walk(w),3);
Object.defineProperty(w,"v",{get(){throw new Error("boom");}});
let boom=false; try{ walk(w); }catch(e){ boom=e.message==="boom"; }
ck("getter-throw",boom,true);
console.log(ok?"all ok":"FAILURES");
