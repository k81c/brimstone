const text = "THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG. PACK MY BOX WITH FIVE DOZEN LIQUOR JUGS! 0123456789";
function loop(n){ let out=0; for(let k=0;k<n;k++){ const r=text.replace(/O/g,"0").replace(/E/g,"3"); out+=r.length+r.charCodeAt(2);} return out; }
const t0=Date.now(); const v=loop(200000); console.log("replaceRegex", Date.now()-t0, v);
function loopStr(n){ let out=0; for(let k=0;k<n;k++){ const r=text.replaceAll("O","0").replaceAll("E","3"); out+=r.length+r.charCodeAt(2);} return out; }
const t1=Date.now(); const v1=loopStr(200000); console.log("replaceAllStr", Date.now()-t1, v1);
function loopTest(n){ const re=/O/; let out=0; for(let k=0;k<n;k++){ if(re.test(text)) out++; } return out; }
const t2=Date.now(); const v2=loopTest(200000); console.log("reTest", Date.now()-t2, v2);
function loopSearch(n){ let out=0; for(let k=0;k<n;k++){ out+=text.search(/O/); } return out; }
const t3=Date.now(); const v3=loopSearch(200000); console.log("strSearch", Date.now()-t3, v3);
function loopMatch(n){ let out=0; for(let k=0;k<n;k++){ const m=text.match(/O/g); out+=m.length; } return out; }
const t4=Date.now(); const v4=loopMatch(200000); console.log("strMatchG", Date.now()-t4, v4);
function loopSplit(n){ let out=0; for(let k=0;k<n;k++){ const p=text.split(" "); out+=p.length; } return out; }
const t5=Date.now(); const v5=loopSplit(200000); console.log("splitStr", Date.now()-t5, v5);
