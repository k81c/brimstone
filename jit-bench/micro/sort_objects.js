function sortObjects(n){let out=0;for(let k=0;k<n;k++){const a=[];let seed=1234567+k;for(let i=0;i<300;i++){seed=(seed*1103515245+12345)&0x7fffffff;a.push({v:seed%10000,i});}a.sort((x,y)=>x.v-y.v||x.i-y.i);out+=a[0].v+a[150].v+a[299].v;}return out;}
const t=Date.now(); console.log(sortObjects(2000), Date.now()-t);
