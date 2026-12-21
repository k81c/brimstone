function bitwise(n){let x=123456789;for(let i=0;i<n;i++){x^=x<<13;x^=x>>>17;x^=x<<5;}return x;}
console.log(bitwise(5000000));
