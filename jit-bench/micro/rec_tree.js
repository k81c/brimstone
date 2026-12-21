function build(d,v){if(d===0)return{v,left:null,right:null};return{v,left:build(d-1,v*2+1),right:build(d-1,v*2+2)};}
function sum(node){if(node===null)return 0;return node.v+sum(node.left)+sum(node.right);}
let out=0; for(let k=0;k<300;k++){const r=build(10,k%7); out+=sum(r)%100000;} console.log(out);
