function eq(a,b,m){if(!Object.is(a,b))throw Error(m+" "+a+" "+b);}
let out=0;
for(let k=0;k<500;k++){
 const m=new Map(),s=new Set();
 for(let i=0;i<50;i++){const key="k"+(i%10);m.set(key,(m.get(key)||0)+i);s.add(i%20);}
 for(const [key,v] of m)out+=v+key.length;
 for(const v of m.values())out+=v;
 for(const key of m.keys())out+=key.length;
 for(const v of s)out+=v;
 for(const [a,b] of s.entries())out+=a+b;
 const mm=new Map([["a",1],["b",2],["c",3]]);const seen=[];
 for(const [key] of mm){seen.push(key);if(key==="a"){mm.set("d",4);mm.delete("b");}}
 eq(seen.join(","),"a,c,d","mutation");
}
console.log("all ok",out);
