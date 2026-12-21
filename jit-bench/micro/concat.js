function f() {
  let a = "abcdefghij", b = "klmnopqrst", s = a + b;
  let t = "αβγδεζηθικ", u = "λμνξοπρστυ", w = t + u;
  let sum = 0, chars = "";
  for (let i = 0; i < 200000; i++) {
    let j = i % 20;
    sum += s.charCodeAt(j) + w.charCodeAt(j);
    chars += s[j];
    if (chars.length > 40) chars = chars.slice(20);
  }
  return sum + ":" + chars;
}
console.log(f());
