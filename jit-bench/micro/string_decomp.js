const text = "The quick brown fox jumps over the lazy dog. Pack my box with five dozen liquor jugs! 0123456789";
function bench(name, n, fn){ const t=Date.now(); let out=0; for(let k=0;k<n;k++) out+=fn(); console.log(name, Date.now()-t, out); }
bench("split",20000,()=>text.split(" ").length);
const words=text.split(" ");
bench("mapUpper",20000,()=>words.map(w=>w.toUpperCase()).length);
bench("upperDirect",20000,()=>{let s=0;for(const w of words)s+=w.toUpperCase().length;return s;});
const upper=words.map(w=>w.toUpperCase());
bench("join",20000,()=>upper.join("-").length);
const joined=upper.join("-");
bench("replaceRegex",20000,()=>joined.replace(/O/g,"0").replace(/E/g,"3").length);
bench("replaceStr",20000,()=>joined.replaceAll("O","0").length);
const replaced=joined.replace(/O/g,"0").replace(/E/g,"3");
bench("splitFilter",20000,()=>replaced.split("-").filter(w=>w.length>3).length);
bench("full",20000,()=>{const w=text.split(" ");const u=w.map(x=>x.toUpperCase());const j=u.join("-");const r=j.replace(/O/g,"0").replace(/E/g,"3");const p=r.split("-").filter(x=>x.length>3);return p.length+r.length+p[2].charCodeAt(1);});
