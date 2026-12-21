function isEven(n){return n===0?true:isOdd(n-1);}
function isOdd(n){return n===0?false:isEven(n-1);}
let out=0; for(let k=0;k<2000;k++) out+=isEven(1000)?1:0; console.log(out);
