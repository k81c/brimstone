function fib(n){return n<2?n:fib(n-1)+fib(n-2);}
let out=0; for(let k=0;k<20;k++) out+=fib(24); console.log(out);
