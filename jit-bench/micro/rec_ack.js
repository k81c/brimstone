function ack(m,n){return m===0?n+1:n===0?ack(m-1,1):ack(m-1,ack(m,n-1));}
let out=0; for(let k=0;k<20;k++) out+=ack(3,7); console.log(out);
