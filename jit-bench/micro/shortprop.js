function work(o,n){let s=0;for(let i=0;i<n;i++){s+=o.x+o.y;}return s;}
let o={x:3,y:4},t=0; for(let k=0;k<10;k++) t+=work(o,30000); console.log(t);
