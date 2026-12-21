const text = "The quick brown fox jumps over the lazy dog. Pack my box with five dozen liquor jugs! 0123456789";
const words = text.split(" ");
const upper = words.map(w => w.toUpperCase());
function bench(name, fn, n) {
  let out = 0;
  const t0 = Date.now();
  for (let k = 0; k < n; k++) out += fn();
  console.log(name, Date.now() - t0, out);
}
bench("splitSpace", () => text.split(" ").length, 200000);
bench("splitDash", () => upper.join("-").split("-").length, 200000);
bench("joinDash", () => upper.join("-").length, 200000);
bench("splitJoin", () => text.split(" ").join("-").length, 200000);
const nums = []; for (let i=0;i<50;i++) nums.push(i*1.5);
bench("joinNums", () => nums.join(",").length, 100000);
const big = []; for (let i=0;i<1000;i++) big.push("w"+i);
bench("joinBig", () => big.join(",").length, 20000);
const longText = big.join(",");
bench("splitBig", () => longText.split(",").length, 20000);
bench("splitEmpty", () => text.split("").length, 100000);
bench("splitLimit", () => text.split(" ", 3).length, 200000);
