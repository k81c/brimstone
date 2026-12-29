use super::*;

#[test]
fn auto_links_hot_short_callees_only_after_a_repeated_jit_call() {
    const CHILD: &str = "BRIMSTONE_TEST_AUTO_CALL_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "rust::jit::direct_link::auto_links_hot_short_callees_only_after_a_repeated_jit_call"])
            .env(CHILD, "1")
            .env("BRIMSTONE_JIT_DIRECT_LINK", "auto")
            .env("BRIMSTONE_JIT_FUNCTION_THRESHOLD", "3")
            .env("BRIMSTONE_JIT_FUNCTION_CACHED_ONLY", "0")
            .output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            function plus(x) { return x + 1; }
            function caller(x) {
                x += 1; x += 2; x += 3; x += 4;
                x -= 1; x -= 2; x -= 3; x -= 4;
                return plus(x);
            }
            plus(1); plus(2); plus(3); plus(4);
            caller(1); caller(2); caller(3); caller(4);
        "#,
        );
        let early = cx.vm().jit_backoff_stats();
        eval_checked(cx, &"if (caller(17) !== 18) throw Error('auto');".repeat(80));
        let hot = cx.vm().jit_backoff_stats();
        // Short Linkable bodies are function entries now, so a few
        // links may already happen during warmup; the hot loop must
        // link through the cache repeatedly.
        assert!(
            hot.linked_calls > early.linked_calls
                && hot.link_call_cache_hits > 0
                && hot.linked_returns > 0,
            "{early:?} {hot:?}"
        );
    });
}

#[test]
fn direct_link_call_with_short_continuation() {
    const CHILD: &str = "BRIMSTONE_TEST_DIRECT_LINK_SHORT_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rust::jit::direct_link::direct_link_call_with_short_continuation",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("BRIMSTONE_JIT_DIRECT_LINK", "wide")
            .env("BRIMSTONE_JIT_FUNCTION_THRESHOLD", "1")
            .env("BRIMSTONE_JIT_FUNCTION_CACHED_ONLY", "0")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "short continuation child failed: {stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "child test did not run: {stdout}\n{stderr}");
        return;
    }

    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            let shortEffects = 0;
            function shortCallee(x) {
                shortEffects++;
                x += 1; x += 2; x += 3; x += 4;
                x -= 1; x -= 2; x -= 3; x -= 4;
                return x + 1;
            }
            function shortCaller(x) {
                x += 1; x += 2; x += 3; x += 4;
                x -= 1; x -= 2; x -= 3; x -= 4;
                return shortCallee(x);
            }
            shortCallee(1);
            shortCaller(1);
        "#,
        );
        let before = cx.vm().jit_backoff_stats();
        eval_checked(
            cx,
            "if (shortCaller(7) !== 8 || shortEffects !== 3) throw Error('short call');",
        );
        let after = cx.vm().jit_backoff_stats();
        // At least one linked call (shortCaller into shortCallee)
        // and linked return. Exact counts vary: the program
        // function is nominated as a builtin callback entry and
        // short bodies are function entries, so the program ->
        // shortCaller boundary may also link depending on
        // admission-slot collisions.
        assert!(after.linked_calls > before.linked_calls, "{before:?} {after:?}");
        assert!(after.linked_returns > before.linked_returns, "{before:?} {after:?}");

        // On its first call the cold callee compiles in ordinary dispatch.
        // Its Ret must be able to find the caller without a linked Call.
        eval_checked(
            cx,
            r#"
            function cold(x) {
                x += 1; x += 2; x += 3; x += 4;
                x -= 1; x -= 2; x -= 3; x -= 4;
                return x + 2;
            }
            function indirect(f, x) {
                x += 1; x += 2; x += 3; x += 4;
                x -= 1; x -= 2; x -= 3; x -= 4;
                return f(x);
            }
            indirect(shortCallee, 1); indirect(shortCallee, 2); indirect(shortCallee, 3);
        "#,
        );
        let before = cx.vm().jit_backoff_stats();
        eval_checked(cx, "if (indirect(cold, 7) !== 9 || shortEffects !== 6) throw Error('cold');");
        let after = cx.vm().jit_backoff_stats();
        assert_eq!(after.linked_calls, before.linked_calls);
        // Cold callee's Ret links back (indirect's may too).
        assert!(after.linked_returns > before.linked_returns, "{before:?} {after:?}");

        // Both entries are shorter than the ordinary eight-instruction prefix.
        // A run longer than the backoff streak must still link both directions.
        eval_checked(
            cx,
            r#"
            function inc(x) { return x + 1; }
            function wrapper(x) { return inc(x); }
            function driveShort(x) {
                x += 1; x += 2; x += 3; x += 4;
                x -= 1; x -= 2; x -= 3; x -= 4;
                return wrapper(x);
            }
            driveShort(1); driveShort(2); driveShort(3); driveShort(4);
        "#,
        );
        let before = cx.vm().jit_backoff_stats();
        eval_checked(cx, &"if (driveShort(8) !== 9) throw Error('chain');".repeat(20));
        let after = cx.vm().jit_backoff_stats();
        // At least two linked calls and returns per iteration
        // (driveShort -> wrapper -> inc); the program boundary
        // may link as well.
        assert!(after.linked_calls - before.linked_calls >= 40, "{before:?} {after:?}");
        assert!(after.linked_returns - before.linked_returns >= 40, "{before:?} {after:?}");
        assert!(after.link_call_cache_hits > before.link_call_cache_hits, "{before:?} {after:?}");

        eval_checked(
            cx,
            r#"
            function other(x) { return x + 2; }
            function choose(f, x) { return f(x); }
            // Warm once. Repeated VM-only calls to this short leaf would
            // suppress the entry before the alternating target test starts.
            other(1); choose(inc, 1);
            for (let i = 0; i < 30; i++) {
                if (choose(i % 2 ? inc : other, i) !== i + (i % 2 ? 1 : 2))
                    throw Error('polymorphic call');
            }
        "#,
        );
        let before = cx.vm().jit_backoff_stats();
        eval_checked(cx, &"if (choose(other, 7) !== 9) throw Error('cached call');".repeat(20));
        let after = cx.vm().jit_backoff_stats();
        assert!(after.link_call_cache_hits > before.link_call_cache_hits, "{before:?} {after:?}");
    });
}

#[test]
fn direct_links_preserve_calls_and_fallbacks() {
    const CHILD: &str = "BRIMSTONE_TEST_DIRECT_LINK_CHILD";
    if let Ok(mode) = std::env::var(CHILD) {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .serialized_heap(None)
                .expose_gc(true),
            |mut cx| {
                eval_checked(
                    cx,
                    r#"
                    let effects = 0;
                    function step(i) {
                        effects++;
                        i += 1; i += 2; i += 3; i += 4;
                        i -= 1; i -= 2; i -= 3; i -= 4;
                        return i + 1;
                    }
                    function caller(n) {
                        let sum = 0;
                        for (let i = 0; i < n; i++) {
                            sum += step(i);
                            sum += 1; sum += 2; sum += 3; sum += 4;
                            sum += 5; sum += 6; sum += 7; sum += 8;
                        }
                        return sum;
                    }
                    // Warm the callee's function entry before the caller's loop.
                    for (let i = 0; i < 100; i++) step(i);
                    if (caller(1200) !== 763800 || effects !== 1300)
                        throw Error('linked call result or side effects');
                "#,
                );
                let jit = cx.vm().jit_stats();
                let links = cx.vm().jit_backoff_stats();
                assert!(jit.native_entries > 0, "{jit:?}");
                assert_eq!(
                    jit.native_entries,
                    links.physical_entries + links.linked_calls + links.linked_returns,
                    "{links:?} {jit:?}"
                );
                if mode == "1" {
                    // Every single segment ends in far fewer than 1024
                    // instructions. Only a shared budget can expire here.
                    assert!(jit.budget_exits > 0, "{jit:?}");
                    assert!(links.linked_calls > 0, "{links:?}");
                    assert!(links.linked_returns > 0, "{links:?}");
                    assert!(links.physical_entries < jit.native_entries, "{links:?} {jit:?}");
                } else {
                    assert_eq!(jit.budget_exits, 0, "{jit:?}");
                    assert_eq!(links.linked_calls, 0, "{links:?}");
                    assert_eq!(links.linked_returns, 0, "{links:?}");
                    assert_eq!(links.physical_entries, jit.native_entries, "{links:?} {jit:?}");
                }

                eval_checked(
                    cx,
                    r#"
                    function leaf(x) {
                        x += 1; x += 2; x += 3; x += 4;
                        x -= 1; x -= 2; x -= 3; x -= 4;
                        return x + this.bias;
                    }
                    const receiver = {leaf, bias: 1};
                    function middle(x) {
                        // Both the prefix and the continuation need eight
                        // useful bytecodes for the existing admission filter.
                        x += 1; x += 2; x += 3; x += 4;
                        x -= 1; x -= 2; x -= 3; x -= 4;
                        x = receiver.leaf(x);
                        x += 1; x += 2; x += 3; x += 4;
                        x += 5; x += 6; x += 7; x += 8;
                        return x;
                    }
                    function outer(n) {
                        let sum = 0;
                        for (let i = 0; i < n; i++) {
                            sum += middle(i);
                            sum += 1; sum += 2; sum += 3; sum += 4;
                            sum += 5; sum += 6; sum += 7; sum += 8;
                        }
                        return sum;
                    }
                    for (let i = 0; i < 100; i++) receiver.leaf(i);
                    for (let i = 0; i < 100; i++) middle(i);
                "#,
                );
                let nested_before = cx.vm().jit_backoff_stats();
                eval_checked(cx, "if (outer(1000) !== 572500) throw Error('nested calls');");
                let nested_after = cx.vm().jit_backoff_stats();
                if mode == "1" {
                    assert!(
                        nested_after.linked_calls - nested_before.linked_calls > 1000,
                        "{nested_before:?} {nested_after:?}"
                    );
                    assert!(
                        nested_after.linked_returns > nested_before.linked_returns,
                        "{nested_after:?}"
                    );
                }

                eval_checked(
                    cx,
                    r#"
                    let riskMode = 0;
                    function risky(i) {
                        effects++;
                        i += 1; i += 2; i += 3; i += 4;
                        i -= 1; i -= 2; i -= 3; i -= 4;
                        if (riskMode === 1 && i === 75) throw Error('expected');
                        if (riskMode === 2 && i === 150) gc.run();
                        return i;
                    }
                    function guarded(n) {
                        let sum = 0;
                        for (let i = 0; i < n; i++) {
                            sum += risky(i);
                            sum += 1; sum += 2; sum += 3; sum += 4;
                            sum += 5; sum += 6; sum += 7; sum += 8;
                        }
                        return sum;
                    }
                    for (let i = 0; i < 100; i++) risky(i);
                    if (guarded(2000) !== 2071000 || effects !== 3400)
                        throw Error('warm risky caller');
                "#,
                );
                let risky_warm = cx.vm().jit_backoff_stats();
                if mode == "1" {
                    assert!(risky_warm.linked_calls > nested_after.linked_calls, "{risky_warm:?}");
                }
                eval_checked(
                    cx,
                    r#"
                    riskMode = 1;
                    let caught = false;
                    try { guarded(100); } catch (e) { caught = e.message === 'expected'; }
                    if (!caught || effects !== 3476) throw Error('callee exception');
                    riskMode = 2;
                    if (guarded(180) !== 22590 || effects !== 3656)
                        throw Error('GC during callee');
                    function recur(n) {
                        if (n === 0) return 0;
                        let x = recur(n - 1);
                        x += 1; x += 2; x += 3; x += 4;
                        x += 5; x += 6; x += 7; x += 8;
                        return x;
                    }
                    if (recur(50) !== 1800) throw Error('recursive calls');
                    if (caller(1200) !== 763800 || effects !== 4856)
                        throw Error('calls after GC');
                "#,
                );
                assert!(cx.vm().jit_stats().gc_repairs > 0);
                let jit = cx.vm().jit_stats();
                let links = cx.vm().jit_backoff_stats();
                assert_eq!(
                    jit.native_entries,
                    links.physical_entries + links.linked_calls + links.linked_returns,
                    "{links:?} {jit:?}"
                );
            },
        );
        return;
    }

    for mode in ["0", "1"] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rust::jit::direct_link::direct_links_preserve_calls_and_fallbacks",
                "--nocapture",
            ])
            .env(CHILD, mode)
            .env("BRIMSTONE_JIT_DIRECT_LINK", mode)
            .env("BRIMSTONE_JIT_FUNCTION_THRESHOLD", "3")
            .env("BRIMSTONE_JIT_FUNCTION_CACHED_ONLY", "0")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "direct link {mode} failed: {stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "child test did not run: {stdout}\n{stderr}");
    }
}

#[test]
fn direct_link_return_falls_back_after_callee_cache_eviction() {
    const CHILD: &str = "BRIMSTONE_TEST_DIRECT_LINK_EVICTION_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rust::jit::direct_link::direct_link_return_falls_back_after_callee_cache_eviction",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("BRIMSTONE_JIT_DIRECT_LINK", "1")
            .env("BRIMSTONE_JIT_FUNCTION_THRESHOLD", "3")
            .env("BRIMSTONE_JIT_FUNCTION_CACHED_ONLY", "0")
            // Room for `drive`, `write` and the setter, but not the workers.
            .env("BRIMSTONE_JIT_CACHE_LIMIT", "3")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "eviction child failed: {stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "child test did not run: {stdout}\n{stderr}");
        return;
    }

    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_set_named_property_resume(true),
        |mut cx| {
            let mut script = String::from(
                r#"
                let stores = 0;
                let last = -1;
            "#,
            );
            for index in 0..8 {
                script.push_str(&format!("function worker{index}() {{ let sum = 0; for (let i = 0; i < 100; i++) sum += i; return sum; }}\n"));
            }
            script.push_str(
                r#"
                const receiver = { set value(v) {
                    stores++; last = v;
                    if (v === 7) {
            "#,
            );
            for index in 0..8 {
                script.push_str(&format!("if (worker{index}() !== 4950) throw Error('worker');\n"));
            }
            script.push_str(
                r#"
                    }
                } };
                function write(x) {
                    x += 1; x += 2; x += 3; x += 4;
                    x -= 1; x -= 2; x -= 3; x -= 4;
                    receiver.value = x;
                    x += 1; x += 2; x += 3; x += 4;
                    x -= 1; x -= 2; x -= 3; x -= 4;
                    return x;
                }
                function drive(x) {
                    x += 1; x += 2; x += 3; x += 4;
                    x -= 1; x -= 2; x -= 3; x -= 4;
                    x = write(x);
                    x += 1; x += 2; x += 3; x += 4;
                    x += 5; x += 6; x += 7; x += 8;
                    return x;
                }
            "#,
            );
            script.push_str(&"if (drive(0) !== 36) throw Error('warmup');\n".repeat(100));
            eval_checked(cx, &script);
            let before = cx.vm().jit_backoff_stats();
            let jit_before = cx.vm().jit_stats();
            eval_checked(
                cx,
                "if (drive(7) !== 43 || stores !== 101 || last !== 7) throw Error('eviction result');",
            );
            let after = cx.vm().jit_backoff_stats();
            let jit_after = cx.vm().jit_stats();
            assert_eq!(after.linked_calls - before.linked_calls, 1, "{before:?} {after:?}");
            assert!(after.link_call_cache_hits > 0, "{after:?}");
            assert_eq!(after.linked_returns - before.linked_returns, 0, "{before:?} {after:?}");
            assert!(jit_after.cache_evictions > jit_before.cache_evictions, "{jit_after:?}");
            assert!(
                after.set_named_property_resume_invalidations
                    > before.set_named_property_resume_invalidations,
                "{after:?}"
            );
        },
    );
}
