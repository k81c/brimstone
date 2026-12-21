// many distinct functions, each called twice: compile waste matters
let t=0;
for(let k=0;k<2000;k++){ const f=new Function("a","let s=a;for(let i=0;i<50;i++)s+=i;return s;"); t+=f(k)+f(k+1); }
console.log(t);
