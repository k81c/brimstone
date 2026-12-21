function f(x){ return x*2+1; }
function g(x){ return x%3; }
function h(x){ return -x; }
let s=0; for(let i=0;i<100000;i++){ s+=f(i*1.5)+g(i*0.5)+h(i); }
console.log(s, Object.is(h(0),-0), f(NaN), g(-5.5), g(5.5), 1/f(-0.5));
