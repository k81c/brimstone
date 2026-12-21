function check(n,g,w){if(g!==w)throw Error(n+" "+g+" != "+w);}
function run(a,f,t){let s=0;for(let r=0;r<300;r++){const b=t===undefined?a.map(f):a.map(f,t);s+=b.length+(b[0]||0);}return s;}
const d=[];for(let i=0;i<500;i++)d.push(i*1.5);
check("double",run(d,x=>x*2+1),300*501);
check("smi",run([1,2,3],x=>x*x),300*4);
const holes=[1,,3];let hr;for(let r=0;r<300;r++)hr=holes.map(x=>x*2);
check("hole len",hr.length,3);check("hole absent",1 in hr,false);
const grow=[1,2,3];let visited=0;
for(let r=0;r<300;r++){visited=0;grow.length=3;grow.map(x=>{visited++;grow.push(9);return x;});}
check("snapshot",visited,3);
const shrink=[1,2,3,4];let shr;
for(let r=0;r<300;r++){shrink.length=4;shr=shrink.map((x,i)=>{if(i===0)shrink.length=2;return x*10;});}
check("shrink hole",3 in shr,false);
check("thisArg",run([1,2],function(x){return x+this.v;},{v:10}),300*13);
class MyArr extends Array{}
let sp=false;for(let r=0;r<300;r++)sp=new MyArr(1,2).map(x=>x+1)instanceof MyArr;
check("species",sp,true);
class NS extends Array{static get[Symbol.species](){return Array;}}
let ns=false;for(let r=0;r<300;r++){const o=new NS(1,2).map(x=>x+1);ns=o instanceof Array&&!(o instanceof NS);}
check("species override",ns,true);
let threw=0;for(let r=0;r<300;r++){try{[1,2,3].map(x=>{if(x===2)throw Error("b");return x;});}catch(e){threw++;}}
check("exception",threw,300);
let poly=0;const cbs=[x=>x+1,x=>x+2];
for(let r=0;r<600;r++)poly+=[10].map(cbs[r&1])[0];
check("poly",poly,300*11+300*12);
let al=0;for(let r=0;r<300;r++)al+=Array.prototype.map.call({0:5,1:6,length:2},x=>x*2)[1];
check("array-like",al,300*12);
let idx=0;for(let r=0;r<300;r++)idx+=[7,8].map((x,i,a)=>x+i+a.length)[1];
check("index",idx,300*11);
// proto indexed property fills hole via resume
Array.prototype[1]=99;
let ph;for(let r=0;r<300;r++)ph=[1,,3].map(x=>x*2);
delete Array.prototype[1];
check("proto hole",ph[1],198);
// frozen source, sealed result species default still works
const frozen=Object.freeze([1,2,3]);check("frozen",run(frozen,x=>x+1),300*5);
// large array budget resume
const big=[];for(let i=0;i<50000;i++)big.push(i);
let bs=0;for(let r=0;r<20;r++)bs+=big.map(x=>x+1)[49999];
check("big",bs,20*50000);
console.log("all ok");
