function kernel(n){let out=0;const name="user123",city="Tokyo";for(let k=0;k<n;k++){let s="";for(let i=0;i<50;i++){s+=`Hello ${name}, from ${city}!`;}out+=s.length;}return out;}
let t=Date.now();let r=kernel(20000);console.log("str",Date.now()-t,r);
