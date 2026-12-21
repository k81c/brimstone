let fails=0; function eq(a,b,m){ if(!Object.is(a,b)){ console.log("FAIL",m,a,b); fails++; } }
// pop IC + plan wrapper
function drain(a){ let s=0; while(a.length>0) s+=a.pop(); return s; }
const popWrap = a => a.pop();
let total=0;
for(let i=0;i<20000;i++){ total+=drain([1,2,3,4]); total+=popWrap([5,6]); }
eq(total, 20000*10+20000*6, "drain");
// empty, holes with proto, frozen/sealed, override, subclass, array-like
eq([].pop(), undefined, "empty");
const holey=[1,,3]; eq(holey.pop(),3,"holey1"); eq(holey.length,2,"holey len");
Array.prototype[1]=99;
const holey2=[1,,3]; holey2.pop(); eq(holey2.pop(),99,"proto hole");
delete Array.prototype[1];
const frozen=Object.freeze([1,2]); try{ frozen.pop(); eq(1,0,"frozen throw"); }catch(e){ eq(e instanceof TypeError,true,"frozen type"); }
eq(frozen.length,2,"frozen len");
const sealed=Object.seal([1,2]); try{ sealed.pop(); }catch(e){}
const ov=[1,2,3]; ov.pop=()=>42; eq(ov.pop(),42,"own override"); eq(ov.length,3,"override len");
class MyArr extends Array {}
const sub=new MyArr(1,2,3); eq(sub.pop(),3,"subclass"); eq(sub.length,2,"subclass len");
eq(Array.prototype.pop.call({0:"a",1:"b",length:2}),"b","array-like");
const sparse=[]; sparse.length=100000; sparse[99999]=7; eq(sparse.pop(),7,"sparse");
eq(sparse.pop(),undefined,"sparse hole");
// recursive tree + deep recursion + shape change + exception
function build(d,v){ if(d===0) return {v,left:null,right:null}; return {v,left:build(d-1,v*2+1),right:build(d-1,v*2+2)}; }
function sum(n){ if(n===null) return 0; return n.v+sum(n.left)+sum(n.right); }
let acc=0; for(let k=0;k<2000;k++) acc+=sum(build(8,k%5))%1000;
function deep(n){ return n===0?0:deep(n-1)+1; }
eq(deep(5000),5000,"deep");
const poly=[{v:1,left:null,right:null},{v:2,left:{v:3,left:null,right:null},right:null}];
let ps=0; for(let i=0;i<20000;i++) ps+=sum(poly[i%2]);
eq(ps,10000*1+10000*5,"poly");
function boom(n){ if(n===0) throw new Error("x"); return boom(n-1); }
try{ boom(100); eq(1,0,"boom"); }catch(e){ eq(e.message,"x","boom msg"); }
console.log(fails===0?"all ok":"FAILURES "+fails, acc);
