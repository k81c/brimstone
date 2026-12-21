const words="The quick brown fox jumps over the lazy dog".split(" ");
function mapUpper(n){let o=0;for(let k=0;k<n;k++)o+=words.map(w=>w.toUpperCase()).length;return o;}
function filterLen(n){let o=0;for(let k=0;k<n;k++)o+=words.filter(w=>w.length>3).length;return o;}
function mapLen(n){let o=0;for(let k=0;k<n;k++)o+=words.map(w=>w.length).length;return o;}
for(const [name,fn] of [["mapUpper",mapUpper],["filterLen",filterLen],["mapLen",mapLen]]){
  const t=Date.now(); console.log(name, Date.now()-t, fn(200000), Date.now()-t);
}
