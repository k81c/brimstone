// Matching, replacing and splitting read slices in place. The results must be those
// for a copy, and nothing outside of the slice may be seen.
function flatCopy(s) { let r = ""; for (let i = 0; i < s.length; i++) r = r + String.fromCharCode(s.charCodeAt(i)); return r.split("").join(""); }
const show = (r) => JSON.stringify(r, (k, v) => (v && v.index !== undefined ? { all: [...v], index: v.index, input: v.input, groups: v.groups, indices: v.indices } : v));
const operations = [
  (s) => s.replace(/b/g, "-"), (s) => s.replace(/b+/, "<>"), (s) => s.replaceAll(/a./g, "é"), (s) => s.replace("ab", "x"), (s) => s.replaceAll("b", "あ"),
  (s) => s.replace(/zz/g, "none"), (s) => s.replace("", "^"), (s) => s.replaceAll("", "|"), (s) => s.search(/b/), (s) => s.search(/zz/), (s) => s.search(/(?<=x)a/),
  (s) => s.match(/a(b)?/), (s) => s.match(/a(b)?/g), (s) => s.match(/(?<first>a)(?<second>c)?/), (s) => /(a)(b)/d.exec(s), (s) => /^ab.*$/.exec(s), (s) => /\bab/.test(s),
  (s) => /(?<!x)ab/.test(s), (s) => /b$/.test(s), (s) => /x/.test(s), (s) => /B/i.test(s), (s) => s.replace(/B/gi, "q"), (s) => s.match(/./gu).length, (s) => s.match(/$/g).length,
  (s) => s.replace(/(?:)/gu, "."), (s) => { const r = /b/y; r.lastIndex = 1; return [r.exec(s), r.lastIndex]; }, (s) => { const r = /b/g, a = []; let m; while ((m = r.exec(s))) a.push(m.index, r.lastIndex); return a; },
  (s) => s.split("b"), (s) => s.split("b", 2), (s) => s.split(""), (s) => s.split("ab"), (s) => s.split("zz"), (s) => s.split(), (s) => s.split(/b/), (s) => s.split("あ"), (s) => s.split(s),
];
// Each text is a slice of a longer string, whose rest must not match.
const texts = [];
for (const inner of ["ab ac abb a bab ca b", "ababababababababab".repeat(3), "ab あいう ab 漢字 bab ab", "\u{1F600}ab \u{1F601}bb ab\u{1F602} a b", "no match here, none at all"]) {
  for (const [before, after] of [["x", "b"], ["xxb", ""], ["", "bbx"], ["b\ud83d", "\ude00b"], ["x".repeat(20), "b".repeat(20)]]) {
    const whole = flatCopy(before + inner + after);
    texts.push([whole.substring(before.length, before.length + inner.length), inner]);
  }
  // A slice of a slice.
  const outer = flatCopy("xxbb" + inner + "bbxx").slice(2);
  texts.push([outer.slice(2, 2 + inner.length), inner]);
}
const expected = operations.map((f) => texts.map(([, inner]) => { try { return show((0, eval)("(" + f + ")")(flatCopy(inner))); } catch (e) { return String(e); } }));
function run(f, text) { let r; for (let i = 0; i < 40; i++) r = f(text); return r; }
for (let round = 0; round < 3; round++) operations.forEach((f, i) => texts.forEach(([text, inner], j) => {
  if (text !== inner) throw new Error("text " + j);
  const actual = show(run(f, text));
  if (actual !== expected[i][j]) throw new Error(f + " on " + j + ": " + actual + " != " + expected[i][j]);
}));
// The usual way to use this: match at the start of what is left of the input.
let rest = flatCopy("word, other word; 12 words\n".repeat(300)), tokens = 0, sum = 0;
while (rest) { const m = /^(\w+)|^[^\w]+/.exec(rest); rest = rest.substring(m[0].length); tokens++; sum = (sum * 31 + m[0].length + (m[1] ? 1 : 0)) | 0; }
if (tokens !== 3000 || rest !== "") throw new Error("tokens " + tokens);
console.log("ok", sum);
