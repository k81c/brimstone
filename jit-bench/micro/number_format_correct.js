function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
function eq(actual, expected, name) {
  check(name + " got " + actual, Object.is(actual, expected) || actual === expected);
}
function warm(fn, n) { let r; for (let i = 0; i < (n || 2000); i++) r = fn(); return r; }

// toFixed exact rounding / edges.
eq(warm(() => (3.14159).toFixed(2)), "3.14", "toFixed pi");
eq(warm(() => (1.005).toFixed(2)), "1.00", "toFixed 1.005");
eq(warm(() => (2.5).toFixed(0)), "3", "toFixed tie up");
eq(warm(() => (-2.5).toFixed(0)), "-3", "toFixed negative tie");
eq(warm(() => (0).toFixed(2)), "0.00", "toFixed zero");
eq(warm(() => (-0).toFixed(2)), "0.00", "toFixed -0");
eq(warm(() => (-0.001).toFixed(2)), "-0.00", "toFixed negative rounded to zero");
eq(warm(() => (-1e21).toFixed(2)), "-1e+21", "toFixed negative exponent");
eq(warm(() => (123.456).toFixed()), "123", "toFixed noarg");
eq(warm(() => (1e21).toFixed(2)), "1e+21", "toFixed 1e21");
eq(warm(() => (Infinity).toFixed(2)), "Infinity", "toFixed inf");
eq(warm(() => (NaN).toFixed(2)), "NaN", "toFixed nan");
eq(warm(() => (0.000001).toFixed(7)), "0.0000010", "toFixed small");
const fixedW = v => v.toFixed(2);
eq(warm(() => fixedW(9.876)), "9.88", "toFixed wrapper");
let rangeThrew = false;
try { warm(() => (1).toFixed(101), 50); } catch (e) { rangeThrew = e instanceof RangeError; }
check("toFixed range throws", rangeThrew);
eq(warm(() => new Number(1.25).toFixed(1)), "1.3", "toFixed Number object generic");

// toString radix 10 / other radix generic.
eq(warm(() => (62.5).toString()), "62.5", "toString double");
eq(warm(() => (42).toString()), "42", "toString smi");
eq(warm(() => (-0).toString()), "0", "toString -0");
eq(warm(() => (NaN).toString()), "NaN", "toString nan");
eq(warm(() => (-Infinity).toString()), "-Infinity", "toString -inf");
eq(warm(() => (255).toString(16)), "ff", "toString radix16 generic");
eq(warm(() => (0.1).toString()), "0.1", "toString 0.1");
const strW = v => v.toString();
eq(warm(() => strW(1.25)), "1.25", "toString wrapper");

// parseFloat prefix semantics.
eq(warm(() => parseFloat("67.5")), 67.5, "parseFloat basic");
eq(warm(() => parseFloat("  -12.5e2xyz")), -1250, "parseFloat prefix");
eq(warm(() => parseFloat("0x10")), 0, "parseFloat hex prefix");
eq(warm(() => parseFloat("Infinity")), Infinity, "parseFloat inf");
eq(warm(() => parseFloat("-Infinityx")), -Infinity, "parseFloat -inf");
check("parseFloat nan", Number.isNaN(warm(() => parseFloat("abc"))));
eq(warm(() => parseFloat(".5")), 0.5, "parseFloat .5");
eq(warm(() => parseFloat("5.")), 5, "parseFloat 5.");
eq(warm(() => parseFloat("1e")), 1, "parseFloat 1e");
eq(warm(() => parseFloat("1e+")), 1, "parseFloat 1e+");
check("parseFloat empty nan", Number.isNaN(warm(() => parseFloat(""))));
eq(warm(() => parseFloat(12.5)), 12.5, "parseFloat number generic");

// parseInt radix / prefix / overflow generic.
eq(warm(() => parseInt("12345", 10)), 12345, "parseInt basic");
eq(warm(() => parseInt("  -42px")), -42, "parseInt prefix");
eq(warm(() => parseInt("0x1f")), 31, "parseInt hex auto");
eq(warm(() => parseInt("0x1f", 16)), 31, "parseInt hex radix");
eq(warm(() => parseInt("ff", 16)), 255, "parseInt ff16");
eq(warm(() => parseInt("z", 36)), 35, "parseInt z36");
check("parseInt nan", Number.isNaN(warm(() => parseInt("abc"))));
check("parseInt radix nan", Number.isNaN(warm(() => parseInt("10", 1))));
eq(warm(() => parseInt("9007199254740993", 10)), 9007199254740992, "parseInt big");
eq(warm(() => parseInt("123456789012345678901234567890", 10)), 1.2345678901234568e29, "parseInt overflow generic");

// Number() conversion.
eq(warm(() => Number("67.5")), 67.5, "Number string");
eq(warm(() => Number("  42  ")), 42, "Number trim");
eq(warm(() => Number("")), 0, "Number empty");
eq(warm(() => Number("0x1f")), 31, "Number hex");
eq(warm(() => Number("0b101")), 5, "Number bin");
eq(warm(() => Number("-0x10")), NaN, "Number -hex nan");
eq(warm(() => Number("Infinity")), Infinity, "Number inf");
eq(warm(() => Number(true)), 1, "Number true");
eq(warm(() => Number(null)), 0, "Number null");
check("Number undefined nan", Number.isNaN(warm(() => Number(undefined))));
check("Number junk nan", Number.isNaN(warm(() => Number("12px"))));
eq(warm(() => Number(3.5)), 3.5, "Number identity");

// String() conversion.
eq(warm(() => String(62.5)), "62.5", "String number");
eq(warm(() => String("x")), "x", "String string");
eq(warm(() => String(true)), "true", "String true");
eq(warm(() => String(null)), "null", "String null");
eq(warm(() => String(undefined)), "undefined", "String undefined");
eq(warm(() => String(-0)), "0", "String -0");

// Non-ASCII whitespace requires the generic parser, including one-byte Latin-1.
eq(warm(() => parseFloat("\u00a0-12.5px")), -12.5, "parseFloat NBSP");
eq(warm(() => parseInt("\u00a02a", 16)), 42, "parseInt NBSP");
eq(warm(() => Number("\u300012.5\u3000")), 12.5, "Number ideographic space");

// Overrides after warmup.
const origFixed = Number.prototype.toFixed;
Number.prototype.toFixed = function () { return "fixed!"; };
eq((1.5).toFixed(2), "fixed!", "toFixed override");
eq(fixedW(1.5), "fixed!", "toFixed wrapper override");
Number.prototype.toFixed = origFixed;
eq(warm(() => (1.5).toFixed(2), 50), "1.50", "toFixed restored");

console.log("all ok");
