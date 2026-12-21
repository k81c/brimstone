function fib(n){return n<2?n:fib(n-1)+fib(n-2);}
function callLoop(n){function add(a,b){return a+b;}let s=0;for(let i=0;i<n;i++)s=add(s,i&7);return s;}
function methodCall(n){const o={v:1,inc(d){this.v+=d;return this.v;}};let s=0;for(let i=0;i<n;i++)s+=o.inc(1)&15;return s+o.v;}
function closureLoop(n){let c=0;const inc=()=>{c+=1;return c;};let s=0;for(let i=0;i<n;i++)s+=inc()&7;return s;}
function trivial(n){const o={v:7,get(){return this.v;}};let s=0;for(let i=0;i<n;i++)s+=o.get();return s;}
for(const [name,f,arg] of [["fib",fib,27],["callLoop",callLoop,2000000],["methodCall",methodCall,1000000],["closureLoop",closureLoop,1000000],["trivial",trivial,1000000]]){
  f(Math.min(arg,1000));
  let best=1e18,sum=0;
  for(let r=0;r<5;r++){const t=Date.now();sum=f(arg);best=Math.min(best,Date.now()-t);}
  console.log(name,best,sum);
}
