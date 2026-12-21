const text = "The quick brown fox jumps over the lazy dog. Pack my box with five dozen liquor jugs! 0123456789";
function bench(name, fn, n){let out=0;const t0=Date.now();for(let k=0;k<n;k++)out+=fn();console.log(name,Date.now()-t0,out);}
bench("splitSpace",()=>text.split(" ").length,200000);
const words=text.split(" ");
bench("joinDash",()=>words.join("-").length,200000);
bench("splitJoin",()=>text.split(" ").join("-").length,200000);
const nums=[];for(let i=0;i<50;i++)nums.push(i*1.5);
bench("joinNums",()=>nums.join(",").length,100000);
const strs=[];for(let i=0;i<50;i++)strs.push("w"+i);
bench("joinStrs50",()=>strs.join(",").length,100000);
bench("splitCsv50",()=>strs.join(",").split(",").length,100000);
