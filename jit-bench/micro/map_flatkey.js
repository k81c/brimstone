function bench(name,fn){const s=Date.now();const r=fn();console.log(name,Date.now()-s,r);}
bench("mapFlatFresh",()=>{const src=[];for(let i=0;i<50;i++)src.push("xxk"+i+"yy");let o=0;for(let k=0;k<3000;k++){const m=new Map();for(let i=0;i<200;i++){const key=src[i%50].slice(2,2+("k"+(i%50)).length);m.set(key,(m.get(key)||0)+i);}o+=m.size;}return o;});
bench("mapConcat",()=>{let o=0;for(let k=0;k<3000;k++){const m=new Map();for(let i=0;i<200;i++){const key="k"+(i%50);m.set(key,(m.get(key)||0)+i);}o+=m.size;}return o;});
