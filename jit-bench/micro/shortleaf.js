function work(o,a){let s=a;s+=o.x*3;s-=o.y;s+=s<<2;s^=s>>3;s+=o.x*o.y;s-=a*7;s+=s&1023;s*=3;s-=o.x;s+=o.y<<4;return s;}
let o={x:3,y:4},t=0; for(let k=0;k<200;k++) t+=work(o,k); console.log(t);
