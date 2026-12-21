function eq(a,b,m){if(!Object.is(a,b))throw Error(m+" "+a+" !== "+b);}
let out=0;
for(let k=0;k<200;k++){
  const m=new Map(), s=new Set();
  for(let i=0;i<100;i++){const key="k"+(i%20);m.set(key,(m.get(key)||0)+i);s.add(i%30);}
  eq(m.size,20,"map size"); eq(s.size,30,"set size");
  eq(m.has("k3"),true,"has"); eq(m.has("nope"),false,"has miss");
  eq(s.has(7),true,"set has"); eq(m.delete("k3"),true,"delete"); eq(m.delete("k3"),false,"delete2");
  eq(s.delete(7),true,"set delete");
  m.set(NaN,1); eq(m.get(NaN),1,"nan key"); m.set(-0,2); eq(m.get(0),2,"-0 key"); eq(m.get(-0),2,"+0 key");
  const o={}; m.set(o,3); eq(m.get(o),3,"object key"); eq(m.get({}),undefined,"object miss");
  s.add(NaN); eq(s.has(NaN),true,"set nan");
  for(const [key,v] of m) out+=1;
  // mutation during iteration
  let c=0; for(const [key,v] of m){ if(c++===0){m.set("new",9); m.delete("k1");} }
  eq(m.get("new"),9,"iter mutation");
}
class MyMap extends Map {}
const mm=new MyMap(); for(let i=0;i<100;i++) mm.set(i,i*2);
eq(mm.get(50),100,"subclass");
let threw=0; try{ Map.prototype.get.call({},1); }catch(e){ threw++; }
try{ Set.prototype.add.call([],1); }catch(e){ threw++; }
eq(threw,2,"wrong receiver");
// overridden method must not take fast path
const m2=new Map(); m2.get=function(k){return 42;};
let t=0; for(let i=0;i<100;i++) t+=m2.get(i);
eq(t,4200,"override");
console.log("all ok",out);
