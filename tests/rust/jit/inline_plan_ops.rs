use super::*;

/// Trial-inlining narrow plan ops (LogNot, GetComputed dense
/// read, shifts) plus the raised caps: exact totals under JIT,
/// including miss shapes (string index, hole, non-SMI shift
/// operands, pointer LogNot) that re-execute generically.
#[test]
fn inline_plan_lognot_getcomputed_shift_semantics() {
    with_test_context(OptionsBuilder::new().jit(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            function notNum(x) { return !x; }
            function elem(a, i) { return a[i] + 1; }
            function shl(x, n) { return x << n; }
            function shr(x, n) { return x >>> n; }
            function big(a, b, c, d, e, f, g, h) {
                var s = a + b; s += c * d; s -= e; s += f * g;
                if (s > h) s -= h; else s += h;
                s = s * 2 + 1; return s;
            }
            var total = 0;
            for (var k = 0; k < 20000; k++) {
                total += (notNum(k % 3) ? 1 : 0)
                    + elem([10, 20, 30], k % 3)
                    + shl(k % 100, k % 5)
                    + (shr(-1 - k, k % 32) % 1000)
                    + big(1, 2, 3, 4, 5, 6, 7, k % 9);
            }
            if (total !== 14471209) throw Error("plan ops total " + total);
            if (notNum(null) !== true || notNum({}) !== false
                || notNum("") !== true || notNum(NaN) !== true)
                throw Error("lognot shapes");
            if (elem("abc", 1) !== "b1") throw Error("string elem");
            var sparse = [1, , 3];
            if (elem(sparse, 1) === elem(sparse, 1))
                throw Error("hole elem should be NaN");
            if (shr(-1, 0) !== 4294967295 || shl(1, 31) !== -2147483648)
                throw Error("shift edges");
            "#,
        );
    });
}
/// GetComputed in non-ordinary plans (loop / recursive /
/// CallArg outer+sub / fusion map+sort) plus the written-
/// argument shadow rule those plans exposed: a read of an
/// argument the body writes must go through the shadow slot
/// even when scanned before the first write, or a loop plan
/// whose progress depends on the argument reads the caller's
/// stale argv on every backedge and never advances (the
/// typescript hang behind the ordinary-plan restriction).
#[test]
fn inline_plan_getcomputed_nonordinary_and_written_arg_loop() {
    with_test_context(OptionsBuilder::new().jit(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            var arr = [3, 1, 4, 1, 5, 9, 2, 6];
            function scan(a, i, n) {
                var s = 0;
                while (i < n) { s += a[i]; i++; }
                return s;
            }
            function rec(a, i) {
                var v = a[i];
                if (i > 0) { i--; return v + rec(a, i); }
                return v;
            }
            function step(a, i, cb) { var v = a[i]; return cb(v + 1); }
            function step2(v, cb) { return cb(v); }
            var total = 0;
            for (var k = 0; k < 20000; k++) {
                total += scan(arr, k % 4, 8)
                    + rec(arr, 7)
                    + step(arr, k % 8, function (x) { return x * 2; })
                    + step2(k % 8, function (x) { return arr[x] + 1; });
            }
            if (total !== 1457500) throw Error("nonordinary total " + total);
            var mapped, looped, sorted;
            for (var r = 0; r < 20000; r++) {
                mapped = arr.map(function (v, i, src) { return src[i] + v; });
                looped = arr.map(function (v, i) {
                    var s = 0;
                    while (i < 3) { s += arr[i]; i++; }
                    return s;
                });
                sorted = [0,1,2,3,4,5,6,7].sort(
                    function (x, y) { return arr[x] - arr[y]; });
            }
            if (mapped.join(",") !== "6,2,8,2,10,18,4,12")
                throw Error("fusion mapped " + mapped);
            if (looped.join(",") !== "8,5,4,0,0,0,0,0")
                throw Error("fusion looped " + looped);
            if (sorted.join(",") !== "1,3,6,0,2,4,7,5")
                throw Error("fusion sorted " + sorted);
            // Miss shapes in a loop plan re-execute generically:
            // hole, string index, and non-SMI key.
            var sparse = [1, , 3];
            function scanOr(a, i, n) {
                var s = 0;
                while (i < n) { var v = a[i]; s += v === undefined ? 10 : v; i++; }
                return s;
            }
            var missTotal = 0;
            for (var m = 0; m < 20000; m++) missTotal += scanOr(sparse, 0, 3);
            if (missTotal !== 14 * 20000) throw Error("hole loop " + missTotal);
            if (scan("abc", 0, 3) !== "0abc") throw Error("string loop");
            "#,
        );
    });
}
