function regexMatch(n) {
  const text = "user@example.com, admin@test.org, foo@bar.co.jp, invalid@, x@y.zz, hello world 123-4567";
  const re = /[\w.]+@[\w.]+\.\w+/g;
  let out = 0;
  for (let k = 0; k < n; k++) {
    const matches = text.match(re);
    out += matches.length + matches[0].length;
    const replaced = text.replace(/\d+/g, "#");
    out += replaced.length;
    const m = /(\d+)-(\d+)/.exec(text);
    out += m[1].length + m[2].length;
  }
  return out;
}
const s=Date.now(); console.log(Date.now()-s, regexMatch(20000), Date.now()-s);
