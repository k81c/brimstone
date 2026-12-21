const text = "The quick brown fox jumps over the lazy dog. Pack my box with five dozen liquor jugs! 0123456789";
const words=text.split(" "); const upper=words.map(w=>w.toUpperCase()); const joined=upper.join("-");
const replaced=joined.replace(/O/g,"0").replace(/E/g,"3"); const parts=replaced.split("-");
function bench(name,n,fn){const t=Date.now();let o=0;for(let k=0;k<n;k++)o+=fn();console.log(name,Date.now()-t,o);}
bench("filterOnly",20000,()=>parts.filter(w=>w.length>3).length);
bench("filterDirect",20000,()=>{let s=0;for(const w of parts)if(w.length>3)s++;return s;});
bench("splitDash",20000,()=>replaced.split("-").length);
bench("mapIdentity",20000,()=>words.map(w=>w).length);
bench("mapLength",20000,()=>words.map(w=>w.length).length);
bench("upperOne",200000,()=>words[1].toUpperCase().length);
bench("replaceOneRegex",20000,()=>joined.replace(/O/g,"0").length);
bench("splitJoin",20000,()=>text.split(" ").join("-").length);
