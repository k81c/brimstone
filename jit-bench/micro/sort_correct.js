function check(name, cond){ if(!cond) throw Error("FAIL "+name); }
// warm up fusion site
for(let k=0;k<20;k++){const a=[3,1,2];a.sort((x,y)=>x-y);check("warm",a.join()==="1,2,3");}
// stability
{const a=[];for(let i=0;i<100;i++)a.push({v:i%5,i});for(let k=0;k<20;k++){const b=a.slice();b.sort((x,y)=>x.v-y.v);for(let i=1;i<100;i++)check("stable",b[i-1].v<b[i].v||(b[i-1].v===b[i].v&&b[i-1].i<b[i].i));}}
// holes + undefined
for(let k=0;k<20;k++){const a=[3,,1,undefined,2,,];a.sort((x,y)=>x-y);check("holes len",a.length===6);check("holes vals",a[0]===1&&a[1]===2&&a[2]===3&&a[3]===undefined);check("holes tail",!(4 in a)&&!(5 in a));}
// NaN comparator
for(let k=0;k<20;k++){const a=[3,1,2];a.sort((x,y)=>NaN);check("nan",a.join()==="3,1,2");}
// non-number comparator result coercion
for(let k=0;k<20;k++){const a=[3,1,2];a.sort((x,y)=>({valueOf(){return x-y;}}));check("coerce",a.join()==="1,2,3");}
// exception mid-sort: array unchanged (gather/writeback)
for(let k=0;k<20;k++){const a=[5,4,3,2,1];let n=0;try{a.sort((x,y)=>{if(++n>3)throw Error("boom");return x-y;});check("throw",false);}catch(e){check("throw msg",e.message==="boom");}check("throw unchanged",a.join()==="5,4,3,2,1");}
// mutation during comparator
for(let k=0;k<20;k++){const a=[3,1,2];a.sort((x,y)=>{a.push(99);return x-y;});check("mutate len",a.length>=3);check("mutate head",a[0]===1&&a[1]===2&&a[2]===3);}
// polymorphic comparator site
{const cmps=[(x,y)=>x-y,(x,y)=>y-x];for(let k=0;k<40;k++){const a=[3,1,2];a.sort(cmps[k%2]);check("poly",k%2?a.join()==="3,2,1":a.join()==="1,2,3");}}
// string comparator (miss path)
for(let k=0;k<20;k++){const a=["ccc","a","bb"];a.sort((x,y)=>x.length-y.length);check("strlen",a.join()==="a,bb,ccc");}
for(let k=0;k<20;k++){const a=["b","a","c"];a.sort((x,y)=>x<y?-1:x>y?1:0);check("strcmp",a.join()==="a,b,c");}
// frozen array throws
for(let k=0;k<20;k++){const a=Object.freeze([3,1,2]);let threw=false;try{a.sort((x,y)=>x-y);}catch(e){threw=true;}check("frozen throws",threw);}
// non-function comparator / default sort excluded
{let threw=false;try{[2,1].sort(42);}catch(e){threw=e instanceof TypeError;}check("nonfn",threw);
 const a=[10,9,80];a.sort();check("default",a.join()==="10,80,9");}
// array-like receiver (miss -> generic)
for(let k=0;k<20;k++){const o={0:3,1:1,2:2,length:3};Array.prototype.sort.call(o,(x,y)=>x-y);check("arraylike",o[0]===1&&o[2]===3);}
// large array
{const a=[];let seed=42;for(let i=0;i<5000;i++){seed=(seed*1103515245+12345)&0x7fffffff;a.push(seed%100000);}a.sort((x,y)=>x-y);for(let i=1;i<a.length;i++)check("large",a[i-1]<=a[i]);}
// arg-prop comparator with || tiebreak
for(let k=0;k<20;k++){const a=[{v:2,i:1},{v:1,i:9},{v:2,i:0}];a.sort((x,y)=>x.v-y.v||x.i-y.i);check("argprop",a[0].i===9&&a[1].i===0&&a[2].i===1);}
// getter prop comparator (miss -> generic each time)
for(let k=0;k<20;k++){let calls=0;const mk=v=>({get v(){calls++;return v;}});const a=[mk(3),mk(1),mk(2)];a.sort((x,y)=>x.v-y.v);check("getter",a[0].v===1&&calls>0);}
console.log("all ok");
