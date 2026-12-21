function bench(name,fn){const s=Date.now();const r=fn();console.log(name,Date.now()-s,r);}
bench("concat",()=>{let o=0;for(let k=0;k<3000;k++)for(let i=0;i<200;i++){const key="k"+(i%50);o+=key.length;}return o;});
bench("mapGetSet",()=>{let o=0;for(let k=0;k<3000;k++){const m=new Map();for(let i=0;i<200;i++){const key="k"+(i%50);m.set(key,(m.get(key)||0)+i);}o+=m.size;}return o;});
bench("mapGetSetPrekey",()=>{const keys=[];for(let i=0;i<50;i++)keys.push("k"+i);let o=0;for(let k=0;k<3000;k++){const m=new Map();for(let i=0;i<200;i++){const key=keys[i%50];m.set(key,(m.get(key)||0)+i);}o+=m.size;}return o;});
bench("setAdd",()=>{let o=0;for(let k=0;k<3000;k++){const s=new Set();for(let i=0;i<200;i++)s.add(i%80);o+=s.size;}return o;});
bench("mapIter",()=>{const m=new Map();for(let i=0;i<50;i++)m.set("k"+i,i*7);let o=0;for(let k=0;k<3000;k++)for(const [key,v] of m)o+=v%97+key.length;return o;});
bench("setForEach",()=>{const s=new Set();for(let i=0;i<80;i++)s.add(i);let o=0;for(let k=0;k<3000;k++)s.forEach(v=>{o+=v%13;});return o;});
bench("construct",()=>{let o=0;for(let k=0;k<3000;k++){const m=new Map();const s=new Set();o+=m.size+s.size;}return o;});
bench("full",()=>{let out=0;for(let k=0;k<3000;k++){const m=new Map();const s=new Set();for(let i=0;i<200;i++){const key="k"+(i%50);m.set(key,(m.get(key)||0)+i);s.add(i%80);}for(const [key,v] of m)out+=v%97+key.length;out+=s.size;s.forEach(v=>{out+=v%13;});}return out;});
