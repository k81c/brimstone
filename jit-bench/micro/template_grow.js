function kernel(n){let out=0;for(let k=0;k<n;k++){let s="";for(let i=0;i<50;i++){s+="Hello user123, age 42, from Tokyo! #7\n";}out+=s.length;}return out;}
let t=Date.now();let r=kernel(20000);console.log("grow",Date.now()-t,r);
