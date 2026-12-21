function f(n){let out=0;for(let k=0;k<n;k++){const a=[];let seed=999+k;for(let i=0;i<500;i++){seed=(seed*1103515245+12345)&0x7fffffff;a.push(seed%100000);}a.sort((x,y)=>x-y);out+=a[0]+a[499];}return out;}
const t=Date.now(); console.log(f(2000), Date.now()-t);
