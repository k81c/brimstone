// template decomposition, mode via argv-like global? use separate files instead
function kernel(n){let out=0;for(let k=0;k<n;k++){const user={name:"user"+k,age:20+(k%50),city:"Tokyo"};let s="";for(let i=0;i<50;i++){s+=`Hello ${user.name}, age ${user.age+i}, from ${user.city}! #${i}\n`;}out+=s.length;}return out;}
let t=Date.now();let r=kernel(5000);console.log("full",Date.now()-t,r);
