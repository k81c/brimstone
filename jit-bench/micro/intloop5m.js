function intLoop(n){let s=0;for(let i=0;i<n;i++){s+=i*3-(i>>2);if(s>1000000000)s-=999999937;}return s;}
console.log(intLoop(5000000));
