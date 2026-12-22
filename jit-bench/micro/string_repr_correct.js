// String representation correctness: segmented builder, sliced
// strings, concat/sliced accessors, flatten forwarding.
// Run under interp, --jit, --jit-gc-stress; prints ok + checksum.
function eq(a, b, what) {
  if (a !== b) throw Error(what + ": " + JSON.stringify(a) + " !== " + JSON.stringify(b));
}
let checksum = 0;
function acc(s) { checksum = (checksum * 31 + s.length) % 1000000007; for (let i = 0; i < s.length; i++) checksum = (checksum * 31 + s.charCodeAt(i)) % 1000000007; }

// Sliced strings: long substring of a comparable parent, nested
// slices, slice of slice boundaries, surrogate pairs split by slice.
const parent = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const slice = parent.slice(10, 49); // 39 of 62: sliced
eq(slice, "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLM", "slice");
eq(slice.slice(5, 30), "fghijklmnopqrstuvwxyzABCD", "nested slice");
eq(slice.substring(0, 16), "abcdefghijklmnop", "substring of slice");
eq(slice.charCodeAt(0), 97, "slice charCodeAt");
eq(slice[38], "M", "slice index");
eq(slice.length, 39, "slice length");
acc(slice); acc(slice.slice(3, 33));
const uni = "αβγδεζηθικλμνξοπρστυφχψωαβγδεζηθικλμνξοπρστυφχψω";
eq(uni.slice(5, 35), uni.substring(5, 35), "two-byte slice");
acc(uni.slice(5, 35));
const astral = "a😀b😀c😀d😀e😀f😀g😀h😀i😀j😀k😀l😀m😀n😀o😀p";
const astralSlice = astral.slice(4, 34);
eq(astralSlice.length, 30, "astral slice length");
eq(astralSlice.codePointAt(0), 0x1F600, "astral codePointAt in slice");
eq(astralSlice.charCodeAt(0), 0xD83D, "high surrogate unit");
eq(astralSlice.charCodeAt(1), 0xDE00, "low surrogate unit");
acc(astralSlice);
// Lone surrogates preserved through slice/concat/equals.
const lone = "\uD800x\uDC00y\uD800\uD800z0123456789abcdefghij";
eq(lone.slice(0, 20).length, 20, "lone surrogate slice length");
eq(lone.slice(0, 20), lone.substring(0, 20), "lone surrogate slice eq");
eq((lone + lone).charCodeAt(0), 0xD800, "rope lone surrogate");
acc(lone.slice(2, 22));

// Concat accessor: charCodeAt/codePointAt/equals/compare across
// segment boundaries, including a surrogate pair split between
// segments and mixed one/two-byte segments.
let rope = "";
for (let i = 0; i < 50; i++) rope += "Hello user123, age 42, from Tokyo! #7\n";
eq(rope.length, 1900, "rope length");
eq(rope.charCodeAt(1000), rope[1000].charCodeAt(0), "rope charCodeAt");
let rope2 = "";
for (let i = 0; i < 50; i++) rope2 += "Hello user123, age 42, from Tokyo! #7\n";
eq(rope === rope2, true, "rope equals rope");
eq(rope < rope2, false, "rope compare equal");
eq(rope <= rope2, true, "rope compare <=");
eq((rope + "x") > rope, true, "rope compare prefix");
eq(("abc" + "def") === "abcdef", true, "small concat eq");
const splitPair = "\uD83D" + "\uDE00" + "0123456789abcdefghij";
eq(splitPair.codePointAt(0), 0x1F600, "surrogate pair across segments");
eq(splitPair.length, 22, "split pair length");
const mixed = "ascii-" + "αβγ" + "-ascii-" + "😀" + "-end0123456789";
eq(mixed, "ascii-αβγ-ascii-😀-end0123456789", "mixed width concat");
eq(mixed.charCodeAt(6), 0x3B1, "mixed charCodeAt");
acc(mixed); acc(rope.slice(100, 1800));
eq(JSON.stringify(slice), '"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLM"', "json sliced");
eq(JSON.stringify(rope.slice(0, 38)), '"Hello user123, age 42, from Tokyo! #7\\n"', "json sliced rope piece");
eq(JSON.stringify(splitPair), '"😀0123456789abcdefghij"', "json split surrogate pair");

// Aliasing: appending never mutates an aliased string.
let s = "start-0123456789-abcdefghij";
const alias = s;
s += "-more-and-more-and-more";
eq(alias, "start-0123456789-abcdefghij", "alias unchanged");
let t = parent.slice(10, 49);
const tAlias = t;
t += "XYZ";
eq(tAlias.length, 39, "slice alias unchanged");
eq(t.length, 42, "slice append length");

// Segmented builder: join (strings, numbers, bools, nullish,
// holes via generic path, rope/sliced elements, two-byte),
// String.prototype.concat, replace/replaceAll, String.raw.
eq(["THE", "QUICK", "BROWN"].join("-"), "THE-QUICK-BROWN", "join");
eq([1, 2.5, true, null, undefined, "x"].join(","), "1,2.5,true,,,x", "join mixed");
eq([rope.slice(0, 38), slice, "end"].join("|").length, 38 + 1 + 39 + 1 + 3, "join rope/slice elements");
eq(["αβ", "γδ", "😀"].join("-"), "αβ-γδ-😀", "join two-byte");
eq([, ,].join("-"), "-", "join holes");
eq([].join("-"), "", "join empty");
eq(["only"].join("-"), "only", "join single");
eq("a".concat("b", "c", 1, true), "abc1true", "String.concat");
eq("".concat(), "", "String.concat empty");
eq("hello world hello".replace(/hello/g, "bye"), "bye world bye", "replace regex");
eq("hello world hello".replaceAll("hello", "bye"), "bye world bye", "replaceAll");
eq("a1b2c3".replace(/\d/g, "#"), "a#b#c#", "replace digits");
eq("αβγ αβγ".replace(/α/g, "Ω"), "Ωβγ Ωβγ", "replace two-byte");
eq(String.raw`a\n${1 + 1}b`, "a\\n2b", "String.raw");
acc(["x".repeat(30), slice, uni.slice(0, 20)].join("~"));

// Split pieces (long pieces sliced), trim, repeat, case.
const words = "aaaaaaaaaaaaaaaaaaaa bbbbbbbbbbbbbbbbbbbb cccccccccccccccccccc";
const parts = words.split(" ");
eq(parts.length, 3, "split count");
eq(parts[1], "bbbbbbbbbbbbbbbbbbbb", "split long piece");
acc(parts[0]); acc(parts[2]);
eq("   padded string here   ".trim(), "padded string here", "trim");
eq("\t\n  x  \r\n".trim(), "x", "trim small");
eq("ab".repeat(10), "abababababababababab", "repeat");
eq("αβ".repeat(5).length, 10, "repeat two-byte");
eq("".repeat(5), "", "repeat empty");
eq("Quick Brown Fox Jumps".toUpperCase(), "QUICK BROWN FOX JUMPS", "upper");
eq("Quick Brown Fox Jumps".toLowerCase(), "quick brown fox jumps", "lower");
eq(slice.toUpperCase(), "ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLM", "upper slice");

// Template chains: flat accumulator, long chain past the bound,
// two-byte fragments, object coercion order.
function tpl(name, age, city, i) { return `Hello ${name}, age ${age}, from ${city}! #${i}\n`; }
eq(tpl("user123", 42, "Tokyo", 7), "Hello user123, age 42, from Tokyo! #7\n", "template");
let longTpl = "";
for (let i = 0; i < 20; i++) longTpl += `segment-${i}-abcdefghij `;
eq(longTpl.length, 20 * 21 + 10, "long template chain length");
acc(longTpl);
eq(`α=${"βγ"}😀=${42}`, "α=βγ😀=42", "two-byte template");
let order = [];
const obj = { toString() { order.push("obj"); return "OBJ"; } };
eq(`x${obj}y${1 + 1}z`, "xOBJy2z", "template coercion");
eq(order.join(","), "obj", "template coercion order");
try { `${Symbol("s")}`; throw Error("symbol template should throw"); }
catch (e) { if (!(e instanceof TypeError)) throw e; }

// Keys: sliced/concat strings as Map/Set/property keys.
const m = new Map();
m.set(slice, 1); m.set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLM", 2);
eq(m.size, 1, "map sliced key identity");
eq(m.get(slice.slice(0, 39)), 2, "map sliced key get");
const handlers = {};
for (let i = 0; i < 20; i++) handlers["ev" + i] = i;
eq(handlers["ev" + 13], 13, "dynamic key");
handlers[slice] = 99;
eq(handlers["abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLM"], 99, "sliced property key");
const set = new Set([rope.slice(0, 100), rope2.slice(0, 100)]);
eq(set.size, 1, "set sliced dedup");

// startsWith/endsWith/includes/indexOf on rope/slice.
eq(rope.startsWith("Hello user123"), true, "rope startsWith");
eq(rope.endsWith("#7\n"), true, "rope endsWith");
eq(slice.includes("xyzABC"), true, "slice includes");
eq(slice.indexOf("xyz"), 23, "slice indexOf");
eq(rope.indexOf("Tokyo", 100), 104, "rope indexOf offset");

// Segmented-builder coercion order: getters/toString run in spec
// order and may mutate the array; separator converts first.
{
  const order = [];
  const arr = [1, 2, 3];
  Object.defineProperty(arr, "1", { get() {
    order.push("get1"); arr[2] = 99;
    return { toString() { order.push("ts1"); return "ONE"; } };
  } });
  eq(arr.join("-"), "1-ONE-99", "join getter mutation");
  eq(order.join(","), "get1,ts1", "join getter order");
  const sepOrder = [];
  const sep = { toString() { sepOrder.push("sep"); return "|"; } };
  eq([].join(sep), "", "join empty separator conversion");
  eq(["only"].join(sep), "only", "join single separator conversion");
  eq(sepOrder.join(","), "sep,sep", "join separator converted for length 0/1");
  eq("2026-12-22-abcdefghij".replace(/(?<y>\d+)-(?<m>\d+)-(?<d>\d+)/, "$<d>/$<m>/$<y>"),
     "22/12/2026-abcdefghij", "replace named captures");
  eq(JSON.stringify("\uD83D" + "\uDE00" + "\uD800" + "x" + "\uDC00" + "0123456789"),
     '"😀\\ud800x\\udc000123456789"', "json lone surrogates across pieces");
  // concat_all past the flat bound takes the rope path; reads
  // through the accessor must still be exact.
  const bigParts = [];
  for (let i = 0; i < 100; i++) bigParts.push("part-" + i + "-abcdefghij");
  const big = bigParts.join("|");
  eq(big.length, bigParts.join("|").length, "big join length");
  eq(big.charAt(500), bigParts.join("|").charAt(500), "big join charAt");
  eq("".concat(...bigParts), bigParts.join(""), "big concat");
  acc(big.slice(100, 900));
}

// Hot sliced charCodeAt/index loops (native sliced path), incl.
// two-byte parent and a slice flattened by a prior operation.
{
  function scan(s, n) {
    let sum = 0;
    for (let i = 0; i < n; i++) {
      sum += s.charCodeAt(i % s.length);
      if (s[i % s.length] === "a") sum += 1;
    }
    return sum;
  }
  const flatScan = scan("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLM", 4000);
  eq(scan(slice, 4000), flatScan, "sliced scan equals flat scan");
  eq(scan(uni.slice(5, 35), 2000), scan(uni.substring(5, 35).split("").join(""), 2000),
     "two-byte sliced scan");
  const fwd = parent.slice(10, 49);
  eq(fwd.toUpperCase(), slice.toUpperCase(), "flatten sliced via toUpperCase");
  eq(scan(fwd, 4000), flatScan, "forwarded sliced scan");
}

// GC churn: keep slices/ropes live across allocations.
const keep = [slice, rope, mixed, astralSlice];
let churn = 0;
for (let i = 0; i < 20000; i++) {
  const x = `churn-${i}-abcdefghij-${i % 97}`;
  churn += x.length + x.slice(6, 20).length;
}
eq(keep[0], "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLM", "slice survives churn");
eq(keep[1].length, 1900, "rope survives churn");
acc(keep[2]); acc(keep[3]);

console.log("ok", checksum, churn);
