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
        assert!(
            stats.function_entries > 0,
            "no function entries: {stats:?}"
        );
    });
}
