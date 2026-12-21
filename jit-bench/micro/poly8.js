const objs=[];for(let k=0;k<8;k++){const o={};for(let j=0;j<k;j++)o['p'+j]=j;o.x=k+1;objs.push(o);}
let s=0;for(let i=0;i<3000000;i++)s+=objs[i&7].x;console.log(s);
