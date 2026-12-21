const keys=[];for(let i=0;i<50;i++)keys.push("k"+i);
let o=0;for(let k=0;k<3000;k++){const m=new Map();for(let i=0;i<200;i++){const key=keys[i%50];m.set(key,(m.get(key)||0)+i);}o+=m.size;}
console.log(o);
