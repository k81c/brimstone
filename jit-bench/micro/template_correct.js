let fails=0; function eq(a,b,m){if(a!==b){console.log("FAIL",m,a,b);fails++;}}
function run(n){
  let out="";
  for(let i=0;i<n;i++){
    const o={toString(){return "obj"+i;}};
    out+=`a${"str"}b${i}c${1.5}d${true}e${null}f${undefined}g${10n}h${o}i${-0}j${NaN}k${Infinity}\n`;
    out+="x"+i+"y"+(i%7)+"z";
    out+=`${`nested${i}`}!`;
  }
  return out;
}
const expected=(()=>{let out="";for(let i=0;i<200;i++){const o={toString(){return "obj"+i;}};out+=`a${"str"}b${i}c${1.5}d${true}e${null}f${undefined}g${10n}h${o}i${-0}j${NaN}k${Infinity}\n`;out+="x"+i+"y"+(i%7)+"z";out+=`${`nested${i}`}!`;}return out;})();
eq(run(200),expected,"mixed");
// coercion order: object valueOf vs later getter
let order=[];
const a={toString(){order.push("a");return "A";}};
const holder={get x(){order.push("x");return "X";}};
let s=""; for(let i=0;i<200;i++){order=[]; s=`${a}-${holder.x}`;}
eq(s,"A-X","order result"); eq(order.join(","),"a,x","order");
// exception identity + accumulator not clobbered observable via catch retry
const sentinel=new Error("boom");
let caught=null;
function boom(n){let acc="start";for(let i=0;i<n;i++){acc+=`v${i}-${{toString(){throw sentinel;}}}`;}return acc;}
try{boom(200);}catch(e){caught=e;}
eq(caught,sentinel,"exception identity");
// Symbol throws TypeError
let symErr=null; function sym(n){let acc="";for(let i=0;i<n;i++){acc+=`v${Symbol("s")}`;}return acc;}
try{sym(200);}catch(e){symErr=e;}
eq(symErr instanceof TypeError,true,"symbol TypeError");
// string + symbol / symbol + string
let e2=null; function ss(n){let acc="";for(let i=0;i<n;i++){acc="x"+Symbol();}return acc;}
try{ss(200);}catch(e){e2=e;} eq(e2 instanceof TypeError,true,"str+symbol");
// object + string valueOf, string + object
function ov(n){let acc="";for(let i=0;i<n;i++){acc={valueOf(){return i;}}+"!";}return acc;}
eq(ov(200),"199!","valueOf+str");
function so(n){let acc="";for(let i=0;i<n;i++){acc="!"+{valueOf(){return i;}};}return acc;}
eq(so(200),"!199","str+valueOf");
// tagged template untouched
function tag(parts,...vals){return parts.join("|")+"#"+vals.join(",");}
let tg=""; for(let i=0;i<200;i++){tg=tag`a${i}b${"x"}c`;}
eq(tg,"a|b|c#199,x","tagged");
// unicode / surrogate
let u=""; for(let i=0;i<200;i++){u=`é${"😀"}${i}𝄞`;}
eq(u,"é😀199𝄞","unicode");
// empty operands
let em=""; for(let i=0;i<200;i++){em=""+"x"+""+i+"";}
eq(em,"x199","empty");
// bigint + string generic, string + bigint fast
let bg=""; for(let i=0;i<200;i++){bg=10n+"!"+i;}
eq(bg,"10!199","bigint+str");
console.log(fails===0?"all ok":"FAILURES "+fails);
