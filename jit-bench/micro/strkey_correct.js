function eq(a,b,m){ if(!Object.is(a,b)) throw Error(m+": "+a+" !== "+b); }
// dynamic get/set loop, shape change
let o={}; let s=0;
for(let k=0;k<5000;k++){ o["ev"+(k%20)]=k; s+=o["ev"+(k%20)]; }
eq(s, 12497500, "loop");
o.extra=7; eq(o["extra"],7,"shape change"); eq(o["ev3"],4983,"after shape");
// getter/setter via proto and own
let proto={}; Object.defineProperty(proto,"g",{get(){return 42;}});
let c=Object.create(proto); c.a=1;
for(let k=0;k<1000;k++){ eq(c["g"],42,"proto getter"); eq(c["a"],1,"own"); }
let backing=0; let d={};
Object.defineProperty(d,"p",{get(){return backing;},set(v){backing=v;}});
for(let k=0;k<1000;k++){ d["p"]=k; eq(d["p"],k,"accessor"); }
eq(backing,999,"setter");
// proto data + shadow
let p2={x:1}; let c2=Object.create(p2);
for(let k=0;k<1000;k++) eq(c2["x"],1,"proto data");
c2["x"]=2; eq(c2["x"],2,"shadow"); eq(p2.x,1,"proto unchanged");
// symbol / numeric keys
let sym=Symbol("s"); let e={}; e[sym]=5; e[3]="three"; e["3"]="three2";
for(let k=0;k<1000;k++){ eq(e[sym],5,"symbol"); eq(e[3],"three2","numeric"); eq(e["3"],"three2","numeric str"); }
// key coercion with side effect + exception
let calls=0; let keyObj={toString(){calls++; return "a";}};
let f={a:9};
for(let k=0;k<100;k++) eq(f[keyObj],9,"coerce");
eq(calls,100,"coerce calls");
let threw=0; let bad={toString(){throw Error("boom");}};
for(let k=0;k<100;k++){ try{ f[bad]; }catch(err){ threw++; } }
eq(threw,100,"coerce throw");
// frozen / non-writable
let g={}; Object.defineProperty(g,"ro",{value:1,writable:false});
for(let k=0;k<100;k++){ g["ro"]=2; eq(g["ro"],1,"readonly"); }
let h=Object.freeze({y:3});
for(let k=0;k<100;k++){ h["y"]=4; h["z"]=5; eq(h["y"],3,"frozen"); eq(h["z"],undefined,"frozen add"); }
// array index via string, length
let arr=[10,20,30];
for(let k=0;k<1000;k++){ eq(arr["1"],20,"arr str index"); eq(arr["length"],3,"arr length"); }
arr["1"]=99; eq(arr[1],99,"arr str set");
// absent
for(let k=0;k<1000;k++) eq(o["nope"+(k%3)],undefined,"absent");
console.log("all ok");
