// same but 200 calls each: warmup amortizes
let t=0; const start=Date.now();
for(let k=0;k<300;k++){
  const f=new Function("o","a","let s=a;s+=o.x*3;s-=o.y;s+=s<<2;s^=s>>3;s+=o.x*o.y;s-=a*7;s+=s&1023;s*=3;s-=o.x;s+=o.y<<4;s+=o.x;s^=a;return s;");
  const o={x:k&15,y:4};
  for(let j=0;j<200;j++) t+=f(o,j);
}
console.log(t, Date.now()-start);
