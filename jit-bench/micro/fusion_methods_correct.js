function check(n,g,w){if(g!==w)throw Error(n+" "+g+" != "+w);}
function rep(f){let v;for(let r=0;r<300;r++)v=f();return v;}
// filter: dense, holes, species, thisArg, mutation, exception, poly, array-like
check("filter",rep(()=>[1,2,3,4,5].filter(x=>x%2===0).join(",")),"2,4");
check("filter holes",rep(()=>[1,,3,,5].filter(x=>x>1).join(",")),"3,5");
check("filter double",rep(()=>[1.5,2.5,3.5].filter(x=>x>2).join(",")),"2.5,3.5");
check("filter truthy",rep(()=>[0,1,"", "a",null,2].filter(x=>x).join(",")),"1,a,2");
check("filter thisArg",rep(()=>[1,2,3].filter(function(x){return x>this.v;},{v:1}).join(",")),"2,3");
class MyArr extends Array{}
check("filter species",rep(()=>new MyArr(1,2,3).filter(x=>x>1)instanceof MyArr),true);
class NS extends Array{static get[Symbol.species](){return Array;}}
check("filter species override",rep(()=>{const o=new NS(1,2,3).filter(x=>x>1);return o instanceof Array&&!(o instanceof NS);}),true);
let grow=[1,2,3],visited=0;
for(let r=0;r<300;r++){visited=0;grow.length=3;grow.filter(x=>{visited++;grow.push(9);return true;});}
check("filter snapshot",visited,3);
let shrink=[1,2,3,4],shr;
for(let r=0;r<300;r++){shrink.length=4;shr=shrink.filter((x,i)=>{if(i===0)shrink.length=2;return true;});}
check("filter shrink",shr.join(","),"1,2");
let threw=0;for(let r=0;r<300;r++){try{[1,2,3].filter(x=>{if(x===2)throw Error("b");return true;});}catch(e){threw++;}}
check("filter exception",threw,300);
const cbs=[x=>x>1,x=>x>2];let poly=0;
for(let r=0;r<600;r++)poly+=[1,2,3].filter(cbs[r&1]).length;
check("filter poly",poly,300*2+300*1);
check("filter array-like",rep(()=>Array.prototype.filter.call({0:5,1:6,length:2},x=>x>5).join(",")),"6");
check("filter index",rep(()=>[7,8,9].filter((x,i,a)=>i+a.length>3).join(",")),"8,9");
// forEach
let fe=0;for(let r=0;r<300;r++)[1,2,3].forEach(x=>x*2);
check("forEach ret",rep(()=>[1].forEach(x=>x)),undefined);
let feh=[];for(let r=0;r<300;r++){feh=[];[1,,3].forEach(x=>{feh.push(x);return x;});}
check("forEach holes",feh.join(","),"1,3");
check("forEach thisArg",rep(()=>{let s=0;[1,2].forEach(function(x){s+=x+this.v;},{v:10});return s;}),23);
// reduce / reduceRight
check("reduce",rep(()=>[1,2,3,4].reduce((a,x)=>a+x,100)),110);
check("reduce noinit",rep(()=>[1,2,3,4].reduce((a,x)=>a+x)),10);
check("reduce holes",rep(()=>[1,,3,,5].reduce((a,x)=>a+x,0)),9);
check("reduce index",rep(()=>[10,10,10].reduce((a,x,i)=>a+x+i,0)),33);
check("reduce double",rep(()=>[1.5,2.5].reduce((a,x)=>a+x,0)),4);
check("reduce empty init",rep(()=>[].reduce((a,x)=>a+x,42)),42);
let emptyThrew=0;for(let r=0;r<300;r++){try{[].reduce((a,x)=>a+x);}catch(e){emptyThrew++;}}
check("reduce empty throws",emptyThrew,300);
let holeThrew=0;for(let r=0;r<300;r++){try{[,].reduce((a,x)=>a+x);}catch(e){holeThrew++;}}
check("reduce all-hole throws",holeThrew,300);
check("reduceRight",rep(()=>[1,2,3].reduceRight((a,x)=>a*10+x,0)),321);
check("reduceRight noinit",rep(()=>[1,2,3].reduceRight((a,x)=>a*10+x)),321);
check("reduceRight holes",rep(()=>[1,,3].reduceRight((a,x)=>a+x,0)),4);
let rrThrew=0;for(let r=0;r<300;r++){try{[].reduceRight((a,x)=>a+x);}catch(e){rrThrew++;}}
check("reduceRight empty throws",rrThrew,300);
// some / every: early exit counts via scope counter (generic path) and fused values
check("some",rep(()=>[1,2,3].some(x=>x===2)),true);
check("some miss",rep(()=>[1,2,3].some(x=>x===9)),false);
check("some holes",rep(()=>[,,].some(x=>true)),false);
check("every",rep(()=>[2,4].every(x=>x%2===0)),true);
check("every fail",rep(()=>[2,3].every(x=>x%2===0)),false);
check("every holes",rep(()=>[,,].every(x=>false)),true);
let calls=0;for(let r=0;r<300;r++){calls=0;[1,2,3,4].some(x=>{calls++;return x===2;});}
check("some early exit count",calls,2);
for(let r=0;r<300;r++){calls=0;[2,4,5,6].every(x=>{calls++;return x%2===0;});}
check("every early exit count",calls,3);
check("some thisArg",rep(()=>[1,2].some(function(x){return x===this.v;},{v:2})),true);
// find / findIndex: holes visited as undefined
check("find",rep(()=>[1,2,3].find(x=>x>1)),2);
check("find miss",rep(()=>[1,2].find(x=>x>9)),undefined);
check("find hole",rep(()=>[1,,3].find(x=>x===undefined)),undefined);
let findCalls=0;for(let r=0;r<300;r++){findCalls=0;[1,,3].find(x=>{findCalls++;return x===undefined;});}
check("find hole visited",findCalls,2);
check("findIndex",rep(()=>[1,2,3].findIndex(x=>x>1)),1);
check("findIndex miss",rep(()=>[1,2].findIndex(x=>x>9)),-1);
check("findIndex hole",rep(()=>[1,,3].findIndex(x=>x===undefined)),1);
check("find thisArg",rep(()=>[1,2].find(function(x){return x===this.v;},{v:2})),2);
// proto indexed property fills hole (resume semantics)
Array.prototype[1]=99;
let ph;for(let r=0;r<300;r++)ph=[1,,3].filter(x=>x>50);
delete Array.prototype[1];
check("proto hole filter",ph.join(","),"99");
Array.prototype[1]=99;
let pr;for(let r=0;r<300;r++)pr=[1,,3].reduce((a,x)=>a+x,0);
delete Array.prototype[1];
check("proto hole reduce",pr,103);
// strict equality plan: NaN, -0, strings, objects
check("strict nan",rep(()=>[NaN,1].filter(x=>x===x).join(",")),"1");
check("strict negzero",rep(()=>[0].some(x=>x===-0)),true);
check("strict string",rep(()=>["a","b"].filter(x=>x==="a").join(",")),"a");
const o1={v:1};
check("strict object",rep(()=>[o1,{v:1}].find(x=>x===o1)),o1);
// large array budget resume per method
const big=[];for(let i=0;i<50000;i++)big.push(i);
let bs=0;for(let r=0;r<20;r++)bs+=big.filter(x=>x%2===0).length;
check("big filter",bs,20*25000);
bs=0;for(let r=0;r<20;r++)bs+=big.reduce((a,x)=>a+(x&1),0);
check("big reduce",bs,20*25000);
bs=0;for(let r=0;r<20;r++)bs+=big.find(x=>x===49999);
check("big find",bs,20*49999);
console.log("all ok");
