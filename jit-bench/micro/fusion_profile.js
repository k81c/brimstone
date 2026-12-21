function run(n,r,label){const a=[];for(let i=0;i<n;i++)a.push(i*1.5);let s=0;const t=Date.now();for(let k=0;k<r;k++){const b=a.map(x=>x*2+1);s+=b[n-1];}console.log(label,Date.now()-t,s);}
run(500,2000,"500x2000"); run(5000,200,"5000x200"); run(50,20000,"50x20000"); run(500,2000,"500x2000b");
