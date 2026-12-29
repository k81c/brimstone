use super::*;

/// Chain calls: generated code pushes the callee frame inline and
/// jumps to the resident callee body; the chained Ret resumes the
/// caller without a segment boundary. Stats mode disables chain
/// emission, so this runs with stats off and reads the folded
/// chain counters from the backoff stats.
#[test]
fn chain_call_enters_resident_callee_and_preserves_semantics() {
    with_test_context(OptionsBuilder::new().jit(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            "use strict";
            function work(x) {
                let s = 0;
                for (let i = 0; i < 10; i++) s += x + i;
                return s;
            }
            let total = 0;
            for (let i = 0; i < 5000; i++) total += work(i % 7);
            if (total !== 374950) throw Error("chain total " + total);

            // Short Linkable wrappers chain through mutual recursion.
            function isEven(n) { return n === 0 ? true : isOdd(n - 1); }
            function isOdd(n) { return n === 0 ? false : isEven(n - 1); }
            let evens = 0;
            for (let i = 0; i < 2000; i++) if (isEven(100)) evens++;
            if (evens !== 2000) throw Error("mutual " + evens);

            // Arguments object and under/over-application see the
            // materialized frame.
            function argsFn(a, b) {
                let s = arguments.length * 100 + (a | 0) + (b | 0);
                for (let i = 0; i < 5; i++) s += i;
                return s;
            }
            let at = 0;
            for (let i = 0; i < 3000; i++) at += argsFn(i % 3) + argsFn(1, 2, 3, 4);
            if (at !== 1572000) throw Error("arguments " + at);

            // Exception through chained frames.
            let finallyCount = 0;
            function thrower(x) {
                try {
                    let s = 0;
                    for (let i = 0; i < 5; i++) s += x;
                    if (x % 100 === 0) throw new Error("boom" + x);
                    return s;
                } finally { finallyCount++; }
            }
            let caught = 0;
            for (let i = 0; i < 3000; i++) {
                try { thrower(i); } catch (e) { caught++; }
            }
            if (caught !== 30 || finallyCount !== 3000)
                throw Error("exception " + caught + " " + finallyCount);

            // Stack overflow misses to the helper and throws.
            function recurse(n) { return recurse(n + 1) + 1; }
            let overflow = "";
            try { recurse(0); } catch (e) { overflow = e.constructor.name; }
            if (overflow !== "RangeError") throw Error("overflow " + overflow);
            "#,
        );
        let stats = cx.vm().jit_backoff_stats();
        assert!(
            stats.chain_fills > 0 && stats.chain_calls > 1000,
            "chain path not taken: {stats:?}"
        );
    });
}

/// Regression: the construct flag in the pushed chain word must
/// not leak into the restored chain slot. When it did, the next
/// chain call in the same segment pushed the flag again and its
/// chained return substituted the receiver (undefined here, in
/// strict mode) for the callee's non-object result, so the
/// predicate below read as falsy after the first chained
/// construct (the lebab Web Tooling Benchmark failure: hoisted
/// variables appeared unregistered because estraverse stopped
/// pushing child nodes).
#[test]
fn chain_construct_flag_does_not_leak_into_next_chain_call() {
    with_test_context(OptionsBuilder::new().jit(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            "use strict";
            function Element(a, b, c, d) {
                this.a = a; this.b = b; this.c = c; this.d = d;
            }
            function isNode(x) {
                return x !== null && typeof x === "object";
            }
            function work(n) {
                let s = 0;
                for (let i = 0; i < n; i++) {
                    const e = new Element(i, i + 1, null, null);
                    if (isNode(e)) s += e.a;
                    if (isNode(null)) s += 1000;
                }
                return s;
            }
            let total = 0;
            for (let iter = 0; iter < 500; iter++) total += work(100);
            if (total !== 2475000) throw Error("chain construct leak " + total);
            "#,
        );
        let stats = cx.vm().jit_backoff_stats();
        assert!(
            stats.chain_fills > 0 && stats.chain_calls > 1000,
            "chain path not taken: {stats:?}"
        );
    });
}

/// Two callees at one site both chain (2-way group); a third
/// callee tombstones the site and every callee keeps exact
/// semantics through the helper path. Two constructors at one
/// Construct site likewise, including the construct flag in
/// the pushed chain word interacting with the way bit restored
/// into chain_last_slot (flagged construct, then plain call).
#[test]
fn chain_call_two_way_polymorphic_site() {
    with_test_context(OptionsBuilder::new().jit(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            "use strict";
            function a(x) { let s = 0; for (let i = 0; i < 8; i++) s += x + i; return s; }
            function b(x) { let s = 100; for (let i = 0; i < 8; i++) s += x * 2 - i; return s; }
            function c(x) { return x + 1000; }
            const fns = [a, b];
            let total = 0;
            for (let i = 0; i < 6000; i++) total += fns[i & 1](i % 5);
            // a: 8x+28, b: 16x+72; 3000 each over x=0..4 repeating
            // per parity class: computed against interpreter below.
            let expect = 0;
            for (let i = 0; i < 6000; i++) expect += (i & 1) ? (16 * (i % 5) + 72) : (8 * (i % 5) + 28);
            if (total !== expect) throw Error("two-way " + total + " " + expect);
            // Third callee tombstones; results stay exact, with
            // allocation churn forcing GC repair of the table.
            const fns3 = [a, b, c];
            let total3 = 0, expect3 = 0;
            for (let i = 0; i < 6000; i++) {
                total3 += fns3[i % 3](i % 5);
                expect3 += [8 * (i % 5) + 28, 16 * (i % 5) + 72, (i % 5) + 1000][i % 3];
                if (i % 500 === 0) { const junk = []; for (let j = 0; j < 2000; j++) junk.push({j}); }
            }
            if (total3 !== expect3) throw Error("tombstone " + total3 + " " + expect3);

            function P(x) { this.x = x; this.y = x + 1; }
            function Q(x) { this.x = x * 3; }
            const ctors = [P, Q];
            let sum = 0;
            for (let i = 0; i < 4000; i++) {
                const o = new ctors[i & 1](i % 7);
                sum += o.x + (o.y === undefined ? 0 : o.y);
                // Plain predicate call right after a chained
                // construct: flag must not leak into its return.
                if (a(1) !== 36) throw Error("flag leak " + a(1));
            }
            let expectSum = 0;
            for (let i = 0; i < 4000; i++) expectSum += (i & 1) ? 3 * (i % 7) : 2 * (i % 7) + 1;
            if (sum !== expectSum) throw Error("two-ctor " + sum + " " + expectSum);
            "#,
        );
        let stats = cx.vm().jit_backoff_stats();
        assert!(
            stats.chain_fills > 0 && stats.chain_calls > 1000,
            "chain path not taken: {stats:?}"
        );
    });
}

/// Wide calls (argc > 8) chain with a loop argument copy;
/// dest aliasing an argument slot and missing parameters stay
/// exact.
#[test]
fn chain_call_wide_arguments() {
    with_test_context(OptionsBuilder::new().jit(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            "use strict";
            function wide(a,b,c,d,e,f,g,h,i,j,k,l) {
                let s = a+b+c+d+e+f+g+h+i+j+k+l;
                for (let n = 0; n < 4; n++) s += n;
                return s;
            }
            function runWide() {
                let total = 0;
                for (let n = 0; n < 200000; n++)
                    total += wide(1,2,3,4,5,6,7,8,9,10,11,n % 3);
                return total;
            }
            const total = runWide();
            let expectWide = 0;
            for (let n = 0; n < 200000; n++) expectWide += 72 + (n % 3);
            if (total !== expectWide) throw Error("wide " + total + " " + expectWide);
            function Wide(a,b,c,d,e,f,g,h,i,j) { this.s = a+b+c+d+e+f+g+h+i+j; }
            function runCtor() {
                let sum = 0;
                for (let n = 0; n < 100000; n++) sum += new Wide(1,2,3,4,5,6,7,8,9,n % 2).s;
                return sum;
            }
            const sum = runCtor();
            if (sum !== 100000 * 45 + 50000) throw Error("wide ctor " + sum);
            "#,
        );
        let stats = cx.vm().jit_backoff_stats();
        assert!(
            stats.chain_fills > 0 && stats.chain_calls > 1000,
            "chain path not taken: {stats:?}"
        );
    });
}

/// Builtin callback entry: a Promise reaction handler is nominated
/// as a function entry by its dispatch, so it compiles and enters
/// natively without a JS caller or a loop backedge requirement.
#[test]
fn promise_then_handler_enters_native_code() {
    with_test_context(OptionsBuilder::new().jit(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            let p = Promise.resolve(0);
            for (let i = 0; i < 5000; i++) {
                p = p.then((v) => {
                    let s = v;
                    for (let j = 0; j < 30; j++) s += j * 3 - (s & 7);
                    return s % 100000;
                });
            }
            let done = -1;
            p.then((v) => { done = v; });
            if (typeof done !== "number") throw Error("promise result");
            "#,
        );
        let stats = cx.vm().jit_stats();
        assert!(stats.function_entries > 0, "no function entries: {stats:?}");
    });
}

/// The micro tests about calls that stay in native code, about the state of an inlined
/// array builtin when a collection runs in its callback, and about the code that all
/// functions share.
#[test]
fn micro_tests_pass_with_and_without_collections() {
    let scripts = [
        include_str!("../../../jit-bench/micro/chain_table_correct.js"),
        include_str!("../../../jit-bench/micro/driver_refill_gc_correct.js"),
        include_str!("../../../jit-bench/micro/shared_code_correct.js"),
        include_str!("../../../jit-bench/micro/call_through_correct.js"),
    ];
    let run = move || {
        for script in scripts {
            for stress in [false, true] {
                with_test_context(
                    OptionsBuilder::new().jit(true).jit_direct_gc_stress(stress),
                    |cx| {
                        eval_checked(cx, script);
                    },
                );
            }
        }
    };
    // Nested getters need more than a test thread has in a debug build.
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

/// The analysis for inlining read the first operand of every instruction, but
/// `PopScope` has none. Only a script compiled at once got that far.
#[test]
fn inline_analysis_accepts_instructions_without_operands() {
    const CHILD: &str = "BRIMSTONE_TEST_NO_OPERANDS_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rust::jit::chain_call::inline_analysis_accepts_instructions_without_operands",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("BRIMSTONE_JIT_FUNCTION_THRESHOLD", "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "child failed: {stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "child test did not run: {stdout}\n{stderr}");
        return;
    }
    with_test_context(OptionsBuilder::new().jit(true), |cx| {
        eval_checked(cx, "if (false) { with ({}) let // ASI\n {} }");
    });
}
