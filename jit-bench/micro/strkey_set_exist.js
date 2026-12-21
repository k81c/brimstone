const o={}; for(let i=0;i<20;i++) o["ev"+i]=0;
let s=0; const t=Date.now();
for(let k=0;k<2000000;k++){o["ev"+(k%20)]=k;s+=o.ev3;}
console.log(s, Date.now()-t);
