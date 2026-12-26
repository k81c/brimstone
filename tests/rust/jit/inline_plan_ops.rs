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
