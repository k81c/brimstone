let s=0; const t=Date.now();
for(let k=0;k<200000;k++){const o={};for(let i=0;i<20;i++)o["ev"+i]=i+k;s+=o.ev19;}
console.log(s, Date.now()-t);
