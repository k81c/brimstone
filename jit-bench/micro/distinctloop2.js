let t=0; const s0=Date.now();
for(let k=0;k<20000;k++){const f=new Function("n","let s=0;for(let i=0;i<n;i++)s+=i*3-(i&7);return s;");t+=f(400);}
console.log(t, Date.now()-s0);
