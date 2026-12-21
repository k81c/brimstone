const o={},keys=[]; for(let i=0;i<20;i++){o["ev"+i]=i*3;keys.push("ev"+i);}
let s=0; const t=Date.now();
for(let k=0;k<2000000;k++) s+=o[keys[k%20]];
console.log(s, Date.now()-t);
