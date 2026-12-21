const text="user@example.com, admin@test.org, foo@bar.co.jp, invalid@, x@y.zz, hello world 123-4567";
function t(name,f){const s=Date.now();let o=0;for(let k=0;k<20000;k++)o+=f(k);console.log(name,Date.now()-s,o);}
const re=/[\w.]+@[\w.]+\.\w+/g;
t("matchG",k=>{const m=text.match(re);return m.length+m[0].length;});
t("replaceDigits",k=>text.replace(/\d+/g,"#").length);
t("execGroups",k=>{const m=/(\d+)-(\d+)/.exec(text);return m[1].length+m[2].length;});
t("testNonLit",k=>/\d+-\d+/.test(text)?1:0);
