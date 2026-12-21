function t(name,f){const s=Date.now();let o=0;for(let k=0;k<20000;k++)o+=f(k);console.log(name,Date.now()-s,o);}
t("toFixed",k=>{let o=0;for(let i=0;i<50;i++)o+=(i*3.14159+k*0.001).toFixed(2).length;return o;});
t("numToString",k=>{let o=0;for(let i=0;i<50;i++)o+=(i*1.25).toString().length;return o;});
t("parseFloatStr",k=>{let o=0;for(let i=0;i<50;i++)o+=parseFloat((i*1.25).toString());return o;});
t("concat",k=>{let s="";for(let i=0;i<50;i++)s+="3.14"+","+"1.25"+";";return s.length;});
t("fullInner",k=>{let s="";for(let i=0;i<50;i++){const v=i*3.14159+k*0.001;s+=v.toFixed(2)+","+parseFloat((i*1.25).toString())+";";}return s.length;});
t("parseIntNum",k=>parseInt("12345",10)%97+Number("67.5")%13);
