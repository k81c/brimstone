const text="user@example.com, admin@test.org, foo@bar.co.jp, invalid@, x@y.zz, hello world 123-4567";
function matchG(n){const re=/[\w.]+@[\w.]+\.\w+/g;let o=0;for(let k=0;k<n;k++){const m=text.match(re);o+=m.length+m[0].length;}return o;}
function replaceD(n){let o=0;for(let k=0;k<n;k++)o+=text.replace(/\d+/g,"#").length;return o;}
function execG(n){let o=0;for(let k=0;k<n;k++){const m=/(\d+)-(\d+)/.exec(text);o+=m[1].length+m[2].length;}return o;}
function testN(n){let o=0;for(let k=0;k<n;k++)o+=/\d+-\d+/.test(text)?1:0;return o;}
for(const [name,f] of [["matchG",matchG],["replaceD",replaceD],["execG",execG],["testN",testN]]){
  f(20000); const s=Date.now(); const o=f(200000); console.log(name,Date.now()-s,o);
}
