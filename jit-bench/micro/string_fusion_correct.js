function check(name, got, want){ if(got!==want) throw new Error(name+": "+got+" !== "+want); }
function run(n){
  const words=["AbC"," dEf ","GHI","ß","ﬀ","İ","  x  ",""];
  let out="";
  for(let k=0;k<n;k++){
    out = words.map(w=>w.toUpperCase()).join("|");
    out += "#" + words.map(w=>w.toLowerCase()).join("|");
    out += "#" + words.map(w=>w.trim()).join("|");
    out += "#" + words.filter(w=>w.length>2).join("|");
    out += "#" + words.map(w=>w.length).join(",");
  }
  return out;
}
const expected = run(1);
check("basic", run(2000), expected);
// override: prepare must miss and generic must observe it
const origUpper = String.prototype.toUpperCase;
String.prototype.toUpperCase = function(){ return "OVERRIDE"; };
check("override", run(2000).split("#")[0], Array(8).fill("OVERRIDE").join("|"));
String.prototype.toUpperCase = origUpper;
check("restored", run(2000), expected);
// non-string elements miss to generic (coercion / TypeError paths)
function mixed(n){ const a=["ab", 12, "cd"]; let o=""; for(let k=0;k<n;k++) o=a.map(w=>w.length).join(","); return o; }
check("mixed length", mixed(2000), "2,,2");
function mixedUpper(n){ const a=["ab","cd"]; let o=""; for(let k=0;k<n;k++) o=a.map(w=>w.toUpperCase()).join(","); return o; }
check("mixed upper", mixedUpper(2000), "AB,CD");
let threw=false;
try { [1,2].map(w=>w.toUpperCase()); } catch(e){ threw = e instanceof TypeError; }
check("number receiver throws", String(threw), "true");
// array length arg
function arrLen(n){ const a=[[1,2],[3],[]]; let o=""; for(let k=0;k<n;k++) o=a.map(w=>w.length).join(","); return o; }
check("array length", arrLen(2000), "2,1,0");
console.log("all ok");
