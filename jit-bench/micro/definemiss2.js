function f(v){ const o={x:v,y:v+1}; return o.x+o.y; }
let t=0; for(let k=0;k<200;k++) t+=f(k); console.log(t);
