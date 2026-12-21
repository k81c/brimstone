function tail(n,acc){return n===0?acc:tail(n-1,acc+n);}
let out=0; for(let k=0;k<2000;k++) out+=tail(1000,0)%1000; console.log(out);
