function eq(a,b,m){if(!Object.is(a,b))throw Error(m+" "+a+" !== "+b);}
let out=0;
// Warm up fusion sites (mature after 8) with scope-store callbacks.
for(let k=0;k<50;k++){
  const m=new Map(); for(let i=0;i<20;i++)m.set("k"+i,i);
  const s=new Set(); for(let i=0;i<20;i++)s.add(i);
  m.forEach((v,key)=>{out+=v+key.length;});
  s.forEach(v=>{out+=v%7;});
}
// Mutation during forEach: added visited, deleted-before-visit skipped.
{
  const m=new Map([["a",1],["b",2],["c",3]]);
  const seen=[];
  for(let k=0;k<20;k++){
    seen.length=0;
    const mm=new Map(m);
    mm.forEach((v,key)=>{seen.push(key); if(key==="a"){mm.set("d",4); mm.delete("b");}});
    eq(seen.join(","),"a,c,d","map forEach mutation");
  }
  const s=new Set([1,2,3]);
  for(let k=0;k<20;k++){
    seen.length=0;
    const ss=new Set(s);
    ss.forEach(v=>{seen.push(v); if(v===1){ss.add(4); ss.delete(2);}});
    eq(seen.join(","),"1,3,4","set forEach mutation");
  }
}
// thisArg, strict/sloppy this.
{
  const m=new Map([["a",1]]);
  const ctx={n:41};
  for(let k=0;k<20;k++){
    let got=0;
    m.forEach(function(v){got=this.n+v;},ctx);
    eq(got,42,"thisArg object");
  }
}
// Exception identity from stub-miss callback.
{
  const s=new Set(["x"]);
  const sentinel=new Error("boom");
  for(let k=0;k<20;k++){
    let caught=null;
    try{ s.forEach(v=>{out+=v.length; throw sentinel;}); }catch(e){caught=e;}
    eq(caught,sentinel,"exception identity");
  }
}
// Scope store then miss-capable op on string value (re-execute once).
{
  const s=new Set([1,"x",3]);
  for(let k=0;k<20;k++){
    let sum=0;
    s.forEach(v=>{sum+=v+1;});
    eq(sum,"2x14","scope store miss re-execute");
  }
  // Store before arg-prop read: plan must not double-store on miss.
  const objs=new Set([{x:1},{x:2},{}]);
  for(let k=0;k<20;k++){
    let sum=0;
    objs.forEach(v=>{sum+=1; sum+=v.x||0;});
    eq(sum,6,"store then arg prop");
  }
}
// Subclass, override, wrong receiver, non-callable.
{
  class MyMap extends Map {}
  const mm=new MyMap([["a",5]]);
  for(let k=0;k<20;k++){let sum=0; mm.forEach(v=>{sum+=v;}); eq(sum,5,"subclass forEach");}
  const m=new Map([["a",1]]);
  const orig=Map.prototype.forEach;
  Map.prototype.forEach=function(cb){cb(99,"z",this);};
  let got=0; m.forEach(v=>{got=v;}); eq(got,99,"override forEach");
  Map.prototype.forEach=orig;
  let threw=false;
  try{ Map.prototype.forEach.call({},()=>{}); }catch(e){threw=e instanceof TypeError;}
  eq(threw,true,"wrong receiver");
  threw=false;
  try{ m.forEach(42); }catch(e){threw=e instanceof TypeError;}
  eq(threw,true,"non-callable");
}
// GetIterator fast path: destructure, for-of, overrides.
for(let k=0;k<50;k++){
  const m=new Map([["a",1],["b",2]]);
  let sum=0;
  for(const [key,v] of m) sum+=v+key.length;
  eq(sum,5,"map destructure");
  const s=new Set([1,2,3]);
  sum=0; for(const v of s) sum+=v;
  eq(sum,6,"set for-of");
  const a=[10,20];
  sum=0; for(const v of a) sum+=v;
  eq(sum,30,"array for-of");
  const [x,y]=a; eq(x+y,30,"array destructure");
}
{
  const a=[1,2,3];
  a[Symbol.iterator]=function(){return {next(){return {done:true};}};};
  let count=0; for(const v of a) count++;
  eq(count,0,"own @@iterator override");
  const m=new Map([["a",1]]);
  const orig=Map.prototype[Symbol.iterator];
  Map.prototype[Symbol.iterator]=function(){return {next(){return {done:true};}};};
  count=0; for(const e of m) count++;
  eq(count,0,"proto @@iterator override");
  Map.prototype[Symbol.iterator]=orig;
}
// IteratorClose: return method must be called when present.
{
  const a=[1,2,3];
  let closed=0;
  const it=a[Symbol.iterator]();
  // Destructure with early completion triggers close on the
  // array iterator; add return to its prototype chain.
  const proto=Object.getPrototypeOf(it);
  proto.return=function(){closed++; return {};};
  for(let k=0;k<20;k++){const [x]=a; eq(x,1,"destructure first");}
  eq(closed,20,"iterator return called");
  delete proto.return;
  closed=0;
  for(let k=0;k<20;k++){const [x]=a;}
  eq(closed,0,"iterator return removed");
}
// Short flat concat keys: content equality across fresh keys.
for(let k=0;k<100;k++){
  const m=new Map();
  for(let i=0;i<50;i++){const key="k"+(i%10); m.set(key,(m.get(key)||0)+i);}
  eq(m.size,10,"flat concat key size");
  eq(m.get("k3"),3+13+23+33+43,"flat concat key value");
  const o={};
  for(let i=0;i<20;i++){o["p"+(i%5)]=i;}
  eq(o.p4,19,"flat concat prop key");
  eq(("ab"+"cd"),"abcd","concat value");
  eq(("é"+"é").length,2,"two-byte concat");
  let s=""; for(let i=0;i<100;i++)s+="x";
  eq(s.length,100,"long concat chain");
}
console.log("all ok",out);
