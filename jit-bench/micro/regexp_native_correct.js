// Native RegExp matching. The first run of each pattern is interpreted and the
// later ones are native, so both have to agree. Fixed patterns also have their
// results written out.
let fails = 0;
function fail(name, got, want) { if (fails++ < 20) console.log("FAIL", name, got, want); }
function run(re, s) {
  const out = [];
  const step = f => { re.lastIndex = 0; try { out.push(f()); } catch (e) { out.push(e.name); } out.push(re.lastIndex); };
  step(() => { const m = re.exec(s); return m && [m.index, ...m]; }); step(() => re.test(s)); step(() => s.search(re));
  step(() => s.match(re)); step(() => s.replace(re, "<x>"));
  step(() => s.split(re)); step(() => s.replace(re, "[$&$1]")); step(() => s.replace(re, (...a) => a.slice(0, -1).join("|")));
  step(() => re.global ? Array.from(s.matchAll(re), m => [m.index, ...m]) : 0);
  return JSON.stringify(out);
}
function same(re, s, name) {
  const want = run(re, s);
  for (let i = 0; i < 12; i++) { const got = run(re, s); if (got !== want) return fail(name || String(re) + " " + JSON.stringify(s), got, want); }
}
function exec(re, s, want) {
  for (let i = 0; i < 60; i++) {
    re.lastIndex = 0; const m = re.exec(s), got = JSON.stringify(m && [m.index, ...m]);
    if (got !== JSON.stringify(want)) return fail("exec " + re, got, JSON.stringify(want));
  }
}
const U = undefined;
exec(/(\d{4})-(\d\d)-(\d\d)/, "on 2026-12-26.", [3, "2026-12-26", "2026", "12", "26"]);
exec(/(a+)(b*)c/, "aab aabbc", [4, "aabbc", "aa", "bb"]);
exec(/(?:(a)|(b)|(c))+/, "abcab", [0, "abcab", U, "b", U]);
exec(/(z)((a+)?(b+)?(c))*/, "zaacbbbcac", [0, "zaacbbbcac", "z", "ac", "a", U, "c"]);
exec(/(?=(a+))a*b\1/, "baaabac", [3, "aba", "a"]);
exec(/(.*?)a(?!(a+)b\2c)\2(.*)/, "baaabaac", [0, "baaabaac", "ba", U, "abaac"]);
exec(/(?<=(\d+)(\d+))$/, "1053", [4, "", "1", "053"]);
exec(/(?<=\1(a))a/, "aaa", [2, "a", "a"]);
exec(/(?<!-)\b\w+/, "-ab cd", [4, "cd"]);
exec(/"((?:[^"\\]|\\.)*)"/, 'x "a\\"b" y', [2, '"a\\"b"', 'a\\"b']);
exec(/^b$/m, "a\nb\nc", [2, "b"]); exec(/^b$/, "a\nb\nc", null); exec(/$/, "ab", [2, ""]);
exec(/a{2,3}?/, "aaaa", [0, "aa"]); exec(/(?:a{2}){2,}b/, "aaaaaab", [0, "aaaaaab"]); exec(/x*/, "aaa", [0, ""]);
exec(/\d+$/, "12a345", [3, "345"]); exec(/\w+\d/, "abc12x", [0, "abc12"]); exec(/.*x/, "axbxc", [0, "axbx"]);
exec(/\bfoo\b/i, "a FOO b", [2, "FOO"]); exec(/[^\W\d]+/, "12ab_3", [2, "ab_"]); exec(/\u3042+/, "\u3041\u3042\u3042", [1, "\u3042\u3042"]);
exec(/[\u3040-\u309f]+|\w+/, "ab\u3042", [0, "ab"]); exec(/\xe9$/, "caf\xe9", [3, "\xe9"]); exec(/[^a]$/, "a\u2028", [1, "\u2028"]);
exec(/\ud83d/, "\u{1f600}", [0, "\ud83d"]); exec(/^.$/u, "\u{1f600}", [0, "\u{1f600}"]); exec(/(?:)/, "", [0, ""]); exec(/[]/, "a", null);
exec(/(?:a|ab)(?:c|bcd)(d*)/, "abcd", [0, "abcd", ""]); exec(/(a)|b/, "b", [0, "b", U]); exec(/((a)|b)*?c/, "abc", [0, "abc", "b", U]);

// Global and sticky walks, one byte and two byte.
for (let i = 0; i < 60; i++) {
  const s = "k1=v1; key2=val2;\u3042=x", re = /([^=;\s]+)=([^;]*)/g, all = []; let m;
  while ((m = re.exec(s))) all.push(m[1] + ":" + m[2] + "@" + re.lastIndex);
  if (all.join() !== "k1:v1@5,key2:val2@16,\u3042:x@20") { fail("walk", all.join()); break; }
  const y = /[a-z]+|\d+/y; y.lastIndex = 0; let n = 0; while (y.test("abc123def!")) n++; if (n !== 3 || y.lastIndex !== 0) { fail("sticky", n); break; }
}
// Long inputs, more backtracking than the stack holds, and more steps than allowed.
const long = "ab ".repeat(40000);
same(/(\w+)\s*$/, long, "long tail"); same(/[^z]*z/, long.slice(0, 3000), "quadratic"); same(/^(?:a+)+$/, "a".repeat(40) + "!", "steps");
// The interpreter's stack overflows here. Native code needs less and may finish.
for (const re of [/(?:\w+\s)*!/y, /(?:a|b|\s)*!/y, /(?=(?:a|b|\s)*!)/y, /(?:(a)|(b)|\s)*!/y]) for (let i = 0; i < 40; i++) {
  let got; re.lastIndex = 0; try { got = re.exec(long); } catch (e) { got = e instanceof RangeError ? null : e; }
  if (got !== null) { fail("long " + re, got, null); break; }
}
let thrown = 0; for (let i = 0; i < 3; i++) try { /^(?:a+)+$/.test("a".repeat(40) + "!"); } catch (e) { thrown += e instanceof RangeError; }
if (typeof process === "undefined" && thrown !== 3) fail("step budget", thrown, 3);
// The same pattern with other flags, and patterns that collections move.
for (let i = 0; i < 3000; i++) {
  const f = ["", "i", "g", "m"][i & 3], re = new RegExp("^b(\\w)", f), m = re.exec("a\nBx"), junk = [i, [i]];
  if (m !== null) { fail("flags", f); break; }
  const k = new RegExp("(x" + (i % 7) + ")y*").exec("..x" + (i % 7) + "yy" + junk.length); if (k[0] !== "x" + (i % 7) + "yy") { fail("moved", k[0]); break; }
}
// Random patterns.
var seed=20261226; function R(n){seed=(seed*1103515245+12345)&0x7fffffff;return (seed>>8)%n} function P(a){return a[R(a.length)]}
var wide=['é','ſ','K','あ','\u2028','\ud83d','\ude00','😀'];
var ng;
function atom(d){switch(R(16)){case 0:case 1:case 2:case 3:return P(['a','b','c','-','1','A']);case 4:return P(['ab','abc','ba1','aab']);case 5:return '.';case 6:return P(['\\d','\\w','\\s','\\D','\\W','\\S']);case 7:return P(['[abc]','[^a]','[a-c1]','[^\\w]','[^]','[\\s\\S]','[]','[é-あ]','[^b-\\u2028]']);
case 8:return P(['\\b','\\B','^','$']);case 9:if(d>0){ng++;return '('+dis(d-1)+')'}return 'a';case 10:if(d>0)return '(?:'+dis(d-1)+')';return 'b';case 11:if(d>0)return P(['(?=','(?!','(?<=','(?<!'])+dis(d-1)+')';return 'c';case 12:return ng?'\\'+(1+R(ng)):'a';case 13:return P(wide);case 14:return P(['\\n','\\u0061','\\xe9']);default:return P(['a','b'])}}
function term(d){var a=atom(d);if(/^(\\b|\\B|\^|\$|\(\?[=!<])/.test(a)&&!/^\(\?:/.test(a))return a;switch(R(9)){case 0:return a+'*';case 1:return a+'+';case 2:return a+'?';case 3:return a+P(['*?','+?','??']);case 4:return a+P(['{2}','{1,3}','{0,2}','{2,}','{1,3}?','{0}']);default:return a}}
function alt(d){var n=1+R(4),s='';while(n--)s+=term(d);return s}
function dis(d){var n=R(5)?1:1+R(3),s=alt(d);while(--n>0)s+='|'+(R(8)?alt(d):'');return s}
function str(w){var n=R(18),s='';while(n--)s+=(w&&!R(4))?P(wide):P(['a','a','b','b','c','1','-',' ','\n','A','ab']);return s}
for (let p = 0; p < 700; p++) {
  ng = 0; const src = dis(3), flags = P(["", "", "g", "y", "i", "m", "s", "gi", "gm", "gy", "u", "iu", "gu", "ims"]); let re;
  try { re = new RegExp(src, flags); } catch (e) { continue; }
  for (let i = 0; i < 4; i++) same(re, str(i > 1));
}
// Sliced input matches over the slice, not the parent storage
// (merge regression: native RegExp received the parent flat
// string without the slice offset/length). Repeated past the
// native compile threshold.
{
  const parent = "x".repeat(16) + "bootstrap-4.0.0.css/extra123" + "y".repeat(16);
  for (let i = 0; i < 500; i++) {
    const m = /^[^/]+$/.exec(parent.slice(16, 35));
    if (!m || m[0] !== "bootstrap-4.0.0.css" || m.index !== 0) { fail("sliced", m && m[0]); break; }
    const m2 = /css$/.exec(parent.slice(16, 35));
    if (!m2 || m2.index !== 16) { fail("sliced-end", m2 && m2.index); break; }
  }
}
if (fails) throw Error("regexp_native_correct: " + fails + " failures");
console.log("regexp_native_correct OK");
