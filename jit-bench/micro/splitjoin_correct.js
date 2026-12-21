let fails = 0;
function eq(actual, expected, name) {
  const a = JSON.stringify(actual), e = JSON.stringify(expected);
  if (a !== e) { console.log("FAIL", name, a, "!=", e); fails++; }
}
function run() {
  eq("a b c".split(" "), ["a","b","c"], "basic");
  eq("a b c".split(), ["a b c"], "noarg");
  eq("a b c".split(undefined), ["a b c"], "undef");
  eq("abc".split(""), ["a","b","c"], "emptysep");
  eq("".split(""), [], "emptyboth");
  eq("".split("x"), [""], "emptytext");
  eq("aXXbXXc".split("XX"), ["a","b","c"], "multi");
  eq("XXaXX".split("XX"), ["","a",""], "edges");
  eq("aaaa".split("aa"), ["","",""], "overlap");
  eq("a b c d".split(" ", 2), ["a","b"], "limit2");
  eq("a b c".split(" ", 0), [], "limit0");
  eq("a b c".split(" ", 1), ["a"], "limit1");
  eq("a b c".split(" ", -1), ["a","b","c"], "limitneg");
  eq("a b c".split(" ", 2.9), ["a","b"], "limitfrac");
  eq("a b c".split(" ", NaN), [], "limitnan");
  eq("a b c".split(" ", Infinity), [], "limitinf");
  eq("a b c".split(" ", "2"), ["a","b"], "limitstr");
  eq("a b c".split(" ", null), [], "limitnull");
  eq("a1b2c".split(1), ["a","b2c"], "sepnum");
  eq("atrueb".split(true), ["a","b"], "sepbool");
  eq("a,b".split(/,/), ["a","b"], "sepregexp");
  eq("a1b2c".split(/(\d)/), ["a","1","b","2","c"], "sepcapture");
  const sym = { [Symbol.split](s, lim) { return ["sym", s, lim]; } };
  eq("hello".split(sym, 5), ["sym","hello",5], "sepsymbol");
  eq("héllo wörld".split(" "), ["héllo","wörld"], "latin1");
  eq("a😀b😀c".split("😀"), ["a","b","c"], "surrogate-sep");
  eq("😀x😀".split(""), ["\ud83d","\ude00","x","\ud83d","\ude00"], "surrogate-empty");
  eq("ĀbĀc".split("Ā"), ["","b","c"], "twobyte");
  eq("abc".split("Ā"), ["abc"], "twobyte-nomatch");
  eq("ĀbĀc".split("b"), ["Ā","Āc"], "twobyte-text-ascii-sep");
  eq(String.prototype.split.call(12321, "2"), ["1","3","1"], "receiver-num");
  eq(String.prototype.split.call({toString(){return "a b";}}, " "), ["a","b"], "receiver-obj");
  let threw = false;
  try { String.prototype.split.call(null, " "); } catch (e) { threw = e instanceof TypeError; }
  eq(threw, true, "receiver-null-throws");
  const concatText = "The quick " + "brown fox";
  eq(concatText.split(" "), ["The","quick","brown","fox"], "concat-text");
  eq("a-b-c".split("-" + ""), ["a","b","c"], "concat-sep");
  // join
  eq(["a","b","c"].join("-"), "a-b-c", "join-basic");
  eq(["a","b"].join(), "a,b", "join-noarg");
  eq(["a","b"].join(undefined), "a,b", "join-undef");
  eq([].join("-"), "", "join-empty");
  eq(["only"].join("-"), "only", "join-single");
  eq([1, 2.5, -0, 1e21, NaN, Infinity].join(","), "1,2.5,0,1e+21,NaN,Infinity", "join-nums");
  eq([true, false, null, undefined].join("|"), "true|false||", "join-prims");
  eq([1,,3].join("-"), "1--3", "join-hole");
  eq(new Array(3).join("-"), "--", "join-allholes");
  eq([{toString(){return "OBJ";}}, "x"].join("-"), "OBJ-x", "join-obj");
  eq([10n, 20n].join("-"), "10-20", "join-bigint");
  threw = false;
  try { [Symbol("s")].join("-"); } catch (e) { threw = e instanceof TypeError; }
  eq(threw, true, "join-symbol-throws");
  eq(["a","b"].join(5), "a5b", "join-sepnum");
  eq(["a","b"].join(null), "anullb", "join-sepnull");
  eq(["hé","😀"].join("Ā"), "héĀ😀", "join-twobyte");
  eq(["a","b"].join("Ā"), "aĀb", "join-twobyte-sep");
  eq(Array.prototype.join.call({0:"a",1:"b",length:2}, "-"), "a-b", "join-arraylike");
  eq(Array.prototype.join.call("abc", "-"), "a-b-c", "join-string-receiver");
  class MyArr extends Array {}
  const sub = MyArr.from(["x","y"]);
  eq(sub.join("-"), "x-y", "join-subclass");
  eq(Object.freeze(["f","g"]).join("-"), "f-g", "join-frozen");
  const protoArr = ["a", , "c"];
  eq(protoArr.join("-"), "a--c", "join-hole2");
  const concatElem = ["ab" + "cd", "ef"];
  eq(concatElem.join("-"), "abcd-ef", "join-concat-elem");
  eq(["a","b"].join("-" + "-"), "a--b", "join-concat-sep");
  // override after warmup
  const origSplit = String.prototype.split;
  let acc = 0;
  for (let i = 0; i < 200; i++) acc += "a b c".split(" ").length + ["x","y"].join("-").length;
  eq(acc, 200 * 6, "warmup");
  String.prototype.split = function() { return ["overridden"]; };
  eq("a b".split(" "), ["overridden"], "split-override");
  String.prototype.split = origSplit;
  eq("a b".split(" "), ["a","b"], "split-restored");
  const origJoin = Array.prototype.join;
  Array.prototype.join = function() { return "joined!"; };
  eq(["a"].join("-"), "joined!", "join-override");
  Array.prototype.join = origJoin;
  eq(["a"].join("-"), "a", "join-restored");
  // polymorphic sites
  function polySplit(s, sep) { return s.split(sep); }
  function polyJoin(a, sep) { return a.join(sep); }
  let pacc = 0;
  for (let i = 0; i < 200; i++) {
    pacc += polySplit("a b", " ").length + polySplit("a,b,c", ",").length;
    pacc += polyJoin(["a","b"], "-").length + polyJoin([1,2,3], ",").length;
  }
  eq(pacc, 200 * (2 + 3 + 3 + 5), "poly");
  eq(polySplit("x-y-z", "-"), ["x","y","z"], "poly-split-result");
  eq(polyJoin([null, "q"], "+"), "+q", "poly-join-result");
}
run();
console.log(fails === 0 ? "all ok" : fails + " FAILURES");
