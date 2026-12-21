function bench(name,fn){const s=Date.now();const r=fn();console.log(name,Date.now()-s,r);}
const m=new Map();for(let i=0;i<50;i++)m.set("k"+i,i*7);
const s=new Set();for(let i=0;i<80;i++)s.add(i);
bench("mapEntriesDestr",()=>{let o=0;for(let k=0;k<3000;k++)for(const [key,v] of m)o+=v%97+key.length;return o;});
bench("mapEntries",()=>{let o=0;for(let k=0;k<3000;k++)for(const e of m)o+=e[1]%97+e[0].length;return o;});
bench("mapValues",()=>{let o=0;for(let k=0;k<3000;k++)for(const v of m.values())o+=v%97;return o;});
bench("mapKeys",()=>{let o=0;for(let k=0;k<3000;k++)for(const key of m.keys())o+=key.length;return o;});
bench("mapForEach",()=>{let o=0;for(let k=0;k<3000;k++)m.forEach((v,key)=>{o+=v%97+key.length;});return o;});
bench("setForEach",()=>{let o=0;for(let k=0;k<3000;k++)s.forEach(v=>{o+=v%13;});return o;});
bench("setForOf",()=>{let o=0;for(let k=0;k<3000;k++)for(const v of s)o+=v%13;return o;});
bench("setValuesForOf",()=>{let o=0;for(let k=0;k<3000;k++)for(const v of s.values())o+=v%13;return o;});
