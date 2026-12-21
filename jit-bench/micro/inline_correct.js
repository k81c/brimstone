function check(name, got, want){ if(got!==want) throw Error(name+" got "+got+" want "+want); }
// B leaf + double/overflow miss
function add(a,b){return a+b;}
let s=0; for(let i=0;i<100000;i++) s=add(s,i&7); check("add",s,350000);
check("add-double",add(1.5,2),3.5);
check("add-overflow",add(2147483647,1),2147483648);
check("add-string",add("a","b"),"ab");
// polymorphic site
function mul(a,b){return a*b;}
let f=add,t=0; for(let i=0;i<100000;i++){ if(i===50000)f=mul; t=f(2,3); } check("poly",t,6);
// method this-prop + shape change
const o={v:1,inc(d){this.v+=d;return this.v;}};
let u=0; for(let i=0;i<100000;i++) u+=o.inc(1)&15; check("method",u+o.v,850001);
const p={v:10,w:0,inc:o.inc}; check("method-shape2",p.inc(5),15); check("method-shape2b",p.v,15);
// getter must not inline-store
const g={_v:3,get v(){return this._v;},inc(d){this.v+=d;return this.v;}};
let gv=0; for(let i=0;i<1000;i++) gv=g.inc(1); check("getter",gv,3);
// closure scope
function make(){let c=0; return ()=>{c+=1;return c;};}
const inc=make(); let cs=0; for(let i=0;i<100000;i++) cs+=inc()&7; check("closure",cs,350000);
const inc2=make(); check("closure2",inc2()+inc2(),3);
// trivial A
const q={v:7,get(){return this.v;}}; let qs=0; for(let i=0;i<100000;i++) qs+=q.get(); check("trivial",qs,700000);
// partial C fib
function fib(n){return n<2?n:fib(n-1)+fib(n-2);}
check("fib",fib(20),6765);
// missing arg
function id(a,b){return b;}
let ids=0; for(let i=0;i<100000;i++) ids+=id(i)===undefined?1:0; check("missing",ids,100000);
// GC pressure after inlining
let gc=0; for(let i=0;i<200000;i++){ const a=[i,i+1]; gc+=add(a[0]&7,1); } check("gc",gc,900000);
console.log("inline_correct ok");
