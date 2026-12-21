function build(depth,v){ if(depth===0) return {v,left:null,right:null}; return {v,left:build(depth-1,v*2+1),right:build(depth-1,v*2+2)}; }
function sum(node){ if(node===null) return 0; return node.v+sum(node.left)+sum(node.right); }
const mode = process.argv ? process.argv[2] : "full";
let out=0; const t0=Date.now();
if(mode==="build"){ for(let k=0;k<300;k++){ const r=build(10,k%7); out+=r.v; } }
else if(mode==="sum"){ const r=build(10,1); for(let k=0;k<300;k++) out+=sum(r)%100000; }
else if(mode==="iter"){ const r=build(10,1); for(let k=0;k<300;k++){ const stack=[r]; let c=0; while(stack.length>0){ const node=stack.pop(); c++; if(node.left)stack.push(node.left); if(node.right)stack.push(node.right);} out+=c; } }
else { for(let k=0;k<300;k++){ const r=build(10,k%7); out+=sum(r)%100000; const stack=[r]; let c=0; while(stack.length>0){ const node=stack.pop(); c++; if(node.left)stack.push(node.left); if(node.right)stack.push(node.right);} out+=c; } }
console.log(mode, Date.now()-t0, out);
