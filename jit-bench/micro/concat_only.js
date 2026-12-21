function f(n){let s=0;for(let k=0;k<n;k++){for(let i=0;i<20;i++){const t="ev"+i;s+=t.length;}}return s;}
console.log(f(100000));
