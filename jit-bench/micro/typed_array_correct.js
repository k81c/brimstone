const values = [0, -0, 1, -1, 1.5, -1.5, 0.5, 2.5, 254.5, 255.5, 127, 128, 255,
    256, -128, -129, 32767, 32768, 65535, 65536, 2147483647, 2147483648,
    -2147483648, -2147483649, 4294967295, 4294967297.9, 9007199254740993,
    9223372036854775807, -9223372036854775808, 1e30, Infinity, -Infinity, NaN,
    1e-320, 3.4028235677973366e38, 16777217, 0.1];
const kinds = ["Int8", "Uint8", "Uint8Clamped", "Int16", "Uint16", "Int32",
    "Uint32", "Float16", "Float32", "Float64"];
function check(cond, name) { if (!cond) throw Error("FAIL " + name); }
// Each kernel is compiled per kind so that one site stays monomorphic.
const kernel = `for (let r = 0; r < 60; r++) {
    for (let i = 0; i < values.length; i++) {
        const k = i % 5;
        a[k] = values[i];
        if (!Object.is(a[k], expected[i])) throw Error("FAIL " + name + " " + values[i] + " " + a[k]);
    }
}`;
function clamp(v) {
    if (!(v > 0)) return 0;
    if (v >= 255) return 255;
    const f = Math.floor(v), d = v - f;
    return d < 0.5 ? f : d > 0.5 ? f + 1 : f + (f % 2);
}
for (const name of kinds) {
    const C = globalThis[name + "Array"];
    const view = new DataView(new ArrayBuffer(8));
    const expected = values.map(v => {
        if (name === "Uint8Clamped") return clamp(v);
        view["set" + name](0, v, true);
        return view["get" + name](0, true);
    });
    const size = C.BYTES_PER_ELEMENT;
    const bytes = new Uint8Array(size * 9);
    const a = new C(bytes.buffer, size, 5);
    new Function("a", "values", "expected", "name", kernel)(a, values, expected, name);
    // Neighbouring elements outside the view stay untouched.
    for (let i = 0; i < size; i++) check(bytes[i] === 0 && bytes[size * 6 + i] === 0, name + " bounds");
    new Function("a", "check", `for (let r = 0; r < 100; r++) {
        for (const k of [-1, 5, 1e9, 1.5, "-0"]) { a[k] = 1; check(a[k] === undefined, "oob " + String(k)); }
        a["1"] = 7; check(a[1] === 7 && a["1"] === 7, "string index");
        a.tag = r; check(a.tag === r, "named");
        a[2] = { valueOf() { return 9; } }; check(a[2] === 9, "coercion");
        a[3] = undefined; a[4] = null; check(a[4] === 0, "null");
        try { a[0] = 1n; check(false, "bigint"); } catch (e) { check(e instanceof TypeError, "bigint"); }
    }`)(a, check);
}
const big = new BigInt64Array(4);
for (let i = 0; i < 400; i++) {
    big[i & 3] = BigInt(-i);
    check(big[i & 3] === BigInt(-i), "BigInt64");
    let threw = false;
    try { big[0] = 1; } catch (e) { threw = e instanceof TypeError; }
    check(threw, "BigInt64 number store");
}
// Resizing invalidates a fixed view that no longer fits, and moves the end of a
// length-tracking one. Transfer detaches.
const buffer = new ArrayBuffer(64, { maxByteLength: 128 });
const tracking = new Int32Array(buffer), fixed = new Int32Array(buffer, 8, 4);
for (let i = 0; i < 1200; i++) {
    const bytes = i < 400 ? 64 : i < 800 ? 16 : 96;
    if (buffer.byteLength !== bytes) buffer.resize(bytes);
    const fits = bytes >= 24, k = i & 3;
    fixed[k] = i;
    check(fixed[k] === (fits ? i : undefined), "fixed view");
    check(fixed.length === (fits ? 4 : 0), "fixed length");
    check(tracking.length === bytes / 4, "tracking length");
    check(tracking[bytes / 4] === undefined, "tracking end");
    tracking[1] = i; check(tracking[1] === i, "tracking");
}
const gone = new Float64Array(8);
for (let i = 0; i < 600; i++) {
    const live = i < 300;
    if (i === 300) gone.buffer.transfer();
    gone[i & 7] = i + 0.5;
    check(gone[i & 7] === (live ? i + 0.5 : undefined), "detached element");
    check(gone.length === (live ? 8 : 0), "detached length");
}
// Coercion may detach the buffer before the store.
const victim = new Int8Array(8);
for (let i = 0; i < 400; i++) {
    victim[1] = i === 300 ? { valueOf() { victim.buffer.transfer(); return 3; } } : i & 63;
    check(victim[1] === (i < 300 ? i & 63 : undefined), "detach in coercion");
}
// The length read must follow the getter that lookup finds.
function lengths(a, want) { for (let i = 0; i < 300; i++) check(a.length === want, "length " + want); }
class Sub extends Uint8Array {}
const sub = new Sub(5), plain = new Uint8Array(3);
lengths(sub, 5); lengths(plain, 3);
Object.defineProperty(Sub.prototype, "length", { get() { return 99; }, configurable: true });
lengths(sub, 99);
const proto = Object.getPrototypeOf(Uint8Array.prototype);
const original = Object.getOwnPropertyDescriptor(proto, "length");
Object.defineProperty(proto, "length", { get() { return 42; }, configurable: true });
lengths(plain, 42);
Object.defineProperty(proto, "length", original);
lengths(plain, 3);
let threw = 0;
for (let i = 0; i < 200; i++) { try { Object.create(plain).length; } catch (e) { threw += e instanceof TypeError; } }
check(threw === 200, "length on wrong receiver");
// One site sees several kinds, dense arrays and strings.
const mixed = [new Uint8Array([1, 2]), [3, 4], new Float64Array([5.5, 6]), "78", new Uint32Array([4e9, 1])];
const wanted = [2, 4, 6, "8", 1], first = [1, 3, 5.5, "7", 4e9];
for (let i = 0; i < 1000; i++) {
    const m = mixed[i % 5];
    check(m[1] === wanted[i % 5] && m[0] === first[i % 5], "mixed");
}
console.log("typed_array_correct OK");
