// few calls, medium body: warmup delay matters
function work(n){let s=0;for(let i=0;i<n;i++){s+=i*3-(i&7);}return s;}
let t=0; for(let k=0;k<20;k++) t+=work(20000); console.log(t);
