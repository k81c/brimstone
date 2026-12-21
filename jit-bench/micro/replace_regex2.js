const text="THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG. PACK MY BOX WITH FIVE DOZEN LIQUOR JUGS! 0123456789";
function run(name,f){const t=Date.now();const v=f(200000);console.log(name,Date.now()-t,v);}
run("literalOnly",n=>{let o=0;for(let k=0;k<n;k++){const re=/O/g;o+=re.lastIndex;}return o;});
run("replaceHoisted",n=>{const re=/O/g;let o=0;for(let k=0;k<n;k++){const r=text.replace(re,"0");o+=r.length;}return o;});
run("replaceLiteral",n=>{let o=0;for(let k=0;k<n;k++){const r=text.replace(/O/g,"0");o+=r.length;}return o;});
run("replaceStrAll",n=>{let o=0;for(let k=0;k<n;k++){const r=text.replaceAll("O","0");o+=r.length;}return o;});
run("replaceStrFirst",n=>{let o=0;for(let k=0;k<n;k++){const r=text.replace("O","0");o+=r.length;}return o;});
run("execLiteral",n=>{let o=0;for(let k=0;k<n;k++){const m=/O/.exec(text);o+=m.index;}return o;});
run("testHoisted",n=>{const re=/O/;let o=0;for(let k=0;k<n;k++){if(re.test(text))o++;}return o;});
