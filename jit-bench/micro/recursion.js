function fib(n){return n<2?n:fib(n-1)+fib(n-2);}
function build(d,v){if(d===0)return{v,left:null,right:null};return{v,left:build(d-1,v*2+1),right:build(d-1,v*2+2)};}
function sum(node){if(node===null)return 0;return node.v+sum(node.left)+sum(node.right);}
function isEven(n){return n===0?true:isOdd(n-1);}
function isOdd(n){return n===0?false:isEven(n-1);}
function tail(n,acc){return n===0?acc:tail(n-1,acc+n);}
function ack(m,n){return m===0?n+1:n===0?ack(m-1,1):ack(m-1,ack(m,n-1));}
let out=0; const t0=Date.now();
out += fib(27);
let t1=Date.now(); console.log("fib", t1-t0, out);
out=0; for(let k=0;k<300;k++){const r=build(10,k%7); out+=sum(r)%100000;}
let t2=Date.now(); console.log("tree", t2-t1, out);
out=0; for(let k=0;k<2000;k++) out+= isEven(1000)?1:0;
let t3=Date.now(); console.log("mutual", t3-t2, out);
out=0; for(let k=0;k<2000;k++) out+= tail(1000,0)%1000;
let t4=Date.now(); console.log("tail", t4-t3, out);
out=0; for(let k=0;k<200;k++) out+= ack(3,7);
let t5=Date.now(); console.log("ack", t5-t4, out);
