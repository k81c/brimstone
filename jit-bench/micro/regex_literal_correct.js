function eq(name, got, want){ const g=JSON.stringify(got), w=JSON.stringify(want);
  if(g!==w) console.log("FAIL",name,g,w); }
function warm(f){ let r; for(let i=0;i<200;i++) r=f(); return r; }
// global / non-global / sticky / lastIndex
eq("g", warm(()=>"aOoO".replace(/O/g,"0")), "a0o0");
eq("nog", warm(()=>"aOoO".replace(/O/,"0")), "a0oO");
let re=/O/g; re.lastIndex=2;
eq("g-lastIndex-reset", warm(()=>"aOoO".replace(re,"0")), "a0o0");
eq("g-lastIndex-after", re.lastIndex, 0);
let re2=/O/; re2.lastIndex=3;
eq("nog-lastIndex-ignored", warm(()=>"aOoO".replace(re2,"0")), "a0oO");
eq("nog-lastIndex-kept", re2.lastIndex, 3);
let re3=/O/y; re3.lastIndex=1;
eq("sticky-hit", warm(()=>{ re3.lastIndex=1; return "aOoO".replace(re3,"0"); }), "a0oO");
eq("sticky-after", re3.lastIndex, 2);
let re4=/O/y; re4.lastIndex=0;
eq("sticky-miss", warm(()=>{ re4.lastIndex=0; return "aOoO".replace(re4,"0"); }), "aOoO");
eq("sticky-miss-after", re4.lastIndex, 0);
let re5=/a/gy;
eq("gy-contiguous", warm(()=>"aaab".replace(re5,"x")), "xxxb");
eq("gy-after", re5.lastIndex, 0);
let re6=/b/gy;
eq("gy-anchor-fail", warm(()=>"aaab".replace(re6,"x")), "aaab");
eq("replaceAll-gy", warm(()=>"aaba".replaceAll(/a/gy,"x")), "xxba");
// empty pattern
eq("empty-g", warm(()=>"abc".replace(/(?:)/g,"-")), "-a-b-c-");
eq("empty-nog", warm(()=>"abc".replace(/(?:)/,"-")), "-abc");
eq("empty-str-all", warm(()=>"abc".replaceAll("","-")), "-a-b-c-");
eq("empty-str", warm(()=>"abc".replace("","-")), "-abc");
eq("empty-u", warm(()=>"a\u{1F600}b".replace(/(?:)/gu,"-")), "-a-\u{1F600}-b-");
eq("empty-nou", warm(()=>"a\u{1F600}b".replace(/(?:)/g,"-")), "-a-\uD83D-\uDE00-b-");
// case insensitive
eq("ci", warm(()=>"aOoO".replace(/o/gi,"0")), "a000");
eq("ci-u-ascii", warm(()=>"aOoO".replace(/o/giu,"0")), "a000");
eq("ci-long-s", warm(()=>"ſsS".replace(/s/gi,"x")), "ſxx");
eq("ci-kelvin-u", warm(()=>"KkK".replace(/k/giu,"x")), "xxx");
eq("ci-kelvin-nou", warm(()=>"KkK".replace(/k/gi,"x")), "Kxx");
// $-patterns miss to generic
eq("dollar-amp", warm(()=>"aOa".replace(/O/g,"[$&]")), "a[O]a");
eq("dollar-dollar", warm(()=>"aOa".replace(/O/g,"$$")), "a$a");
eq("dollar-backtick", warm(()=>"aOa".replace(/O/,"$`")), "aaa");
eq("dollar-quote", warm(()=>"aOa".replace(/O/,"$'")), "aaa");
eq("dollar-str", warm(()=>"aOa".replaceAll("O","$&$&")), "aOOa");
// non-literal miss
eq("nonliteral", warm(()=>"a1b22c".replace(/\d+/g,"#")), "a#b#c");
eq("escaped-dot", warm(()=>"a.b".replace(/\./g,"-")), "a-b");
eq("class", warm(()=>"a1b".replace(/[0-9]/g,"#")), "a#b");
// unicode / two-byte text and pattern
eq("two-byte", warm(()=>"αβγαβ".replace(/β/g,"B")), "αBγαB");
eq("surrogate-pat", warm(()=>"x\u{1F600}y\u{1F600}".replace(/\u{1F600}/gu,"E")), "xEyE");
eq("lone-surrogate-text", warm(()=>"a\uD83Db".replace(/b/g,"B")), "a\uD83DB");
eq("repl-two-byte", warm(()=>"aOa".replace(/O/g,"ββ")), "aββa");
eq("no-match", warm(()=>"abc".replace(/z/g,"0")), "abc");
eq("overlap", warm(()=>"aaaa".replace(/aa/g,"b")), "bb");
eq("overlap2", warm(()=>"aaa".replaceAll("aa","b")), "ba");
// string pattern
eq("str-first", warm(()=>"aOoO".replace("O","0")), "a0oO");
eq("str-all", warm(()=>"aOoO".replaceAll("O","0")), "a0o0");
eq("str-multi", warm(()=>"abcabc".replaceAll("bc","X")), "aXaX");
// replaceAll non-global regex throws
let threw=false; try{ warm(()=>"abc".replaceAll(/b/,"x")); }catch(e){ threw=e instanceof TypeError; }
eq("replaceAll-nonglobal-throws", threw, true);
// function replacement miss
eq("fn-repl", warm(()=>"a1b2".replace(/\d/g, m=>"#"+m)), "a#1b#2");
eq("fn-repl-lit", warm(()=>"aObO".replace(/O/g, ()=>"0")), "a0b0");
// coercion miss
eq("coerce-receiver", warm(()=>String.prototype.replace.call(12321,/2/g,"x")), "1x3x1");
eq("coerce-repl", warm(()=>"aOa".replace(/O/g,0)), "a0a");
eq("coerce-search", warm(()=>"a1a".replace(1,"x")), "axa");
let threw2=false; try{ warm(()=>String.prototype.replace.call(null,/a/g,"x")); }catch(e){ threw2=e instanceof TypeError; }
eq("null-receiver-throws", threw2, true);
// search / test
eq("search", warm(()=>"abcOdef".search(/O/)), 3);
eq("search-miss", warm(()=>"abc".search(/z/)), -1);
eq("search-sticky", warm(()=>"abc".search(/b/y)), -1);
eq("search-sticky0", warm(()=>"abc".search(/a/y)), 0);
let re7=/O/g; re7.lastIndex=5;
eq("search-lastIndex", warm(()=>"abcOdef".search(re7)), 3);
eq("search-lastIndex-kept", re7.lastIndex, 5);
let re8=/O/g;
eq("test-g1", warm(()=>{ re8.lastIndex=0; return re8.test("aOoO"); }), true);
eq("test-g-after", re8.lastIndex, 2);
eq("test-g2", re8.test("aOoO"), true);
eq("test-g-after2", re8.lastIndex, 4);
eq("test-g3-fail", re8.test("aOoO"), false);
eq("test-g-after3", re8.lastIndex, 0);
let re9=/O/y; re9.lastIndex=2;
eq("test-sticky-miss", warm(()=>{ re9.lastIndex=2; return re9.test("aOoO"); }), false);
eq("test-sticky-after", re9.lastIndex, 0);
eq("test-nog", warm(()=>/O/.test("abc")), false);
eq("test-ci", warm(()=>/o/i.test("aOa")), true);
// override: Symbol.replace
let re10=/O/g; re10[Symbol.replace]=(s,r)=>"OVERRIDDEN";
eq("own-symbol-replace", warm(()=>"aOa".replace(re10,"0")), "OVERRIDDEN");
const origReplace=RegExp.prototype[Symbol.replace];
RegExp.prototype[Symbol.replace]=function(s,r){ return "PROTO"; };
eq("proto-symbol-replace", warm(()=>"aOa".replace(/O/g,"0")), "PROTO");
RegExp.prototype[Symbol.replace]=origReplace;
eq("proto-restored", warm(()=>"aOa".replace(/O/g,"0")), "a0a");
// override exec
let re11=/O/g; re11.exec=()=>null;
eq("own-exec", warm(()=>"aOa".replace(re11,"0")), "aOa");
// flags getter override
const flagsDesc=Object.getOwnPropertyDescriptor(RegExp.prototype,"flags");
Object.defineProperty(RegExp.prototype,"flags",{get(){ return ""; }, configurable:true});
eq("flags-override", warm(()=>"aOoO".replace(/O/g,"0")), "a0oO");
Object.defineProperty(RegExp.prototype,"flags",flagsDesc);
eq("flags-restored", warm(()=>"aOoO".replace(/O/g,"0")), "a0o0");
// subclass
class MyRe extends RegExp {}
eq("subclass", warm(()=>"aOa".replace(new MyRe("O","g"),"0")), "a0a");
// lastIndex weird types
let re12=/O/y; re12.lastIndex="1";
eq("lastIndex-string", warm(()=>{ re12.lastIndex="1"; return "aOoO".replace(re12,"0"); }), "a0oO");
let re13=/O/y; re13.lastIndex=-5;
eq("lastIndex-negative", warm(()=>{ re13.lastIndex=-5; return "aOoO".replace(re13,"0"); }), "aOoO");
let re14=/O/y; re14.lastIndex=1.9;
eq("lastIndex-fraction", warm(()=>{ re14.lastIndex=1.9; return "aOoO".replace(re14,"0"); }), "a0oO");
// concat receiver / replacement
eq("concat-recv", warm(()=>("aO"+"bO").replace(/O/g,"0")), "a0b0");
eq("concat-repl", warm(()=>"aOa".replace(/O/g,"x"+"y")), "axy a".replace(" ",""));
// large
eq("large", warm(()=>{ const s="ab".repeat(5000); return s.replace(/b/g,"B").length; }), 10000);
console.log("all ok");
