let t=0; const s0=Date.now();
for(let k=0;k<1000000;k++){let s=0;for(let i=0;i<10;i++)s+=i*3-(i&7);t+=s;}
console.log(t, Date.now()-s0);
