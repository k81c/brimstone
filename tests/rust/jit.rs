use std::{rc::Rc, sync::Mutex};

use brimstone_core::{
    common::{
        error::FormatOptions,
        options::{JitReadTier, OptionsBuilder},
        wtf_8::Wtf8String,
    },
    parser::source::Source,
    runtime::{
        Context, ContextBuilder,
        bytecode::jit::JitStats,
        gc::{GcType, Heap},
    },
};

fn run(script: &str, jit: bool, gc_stress: bool) -> JitStats {
    brimstone_serialized_heap::init();
    let options = OptionsBuilder::new()
        .jit(jit)
        .jit_stats(jit)
        .jit_gc_stress(gc_stress)
        .build()
        .unwrap();
    let cx = ContextBuilder::new()
        .set_options(Rc::new(options))
        .build()
        .unwrap();
    let source =
        Rc::new(Source::new_for_string("<jit test>", Wtf8String::from_str(script)).unwrap());
    let (result, stats) = cx.execute_then_drop(|mut cx| {
        let mut result = cx
            .evaluate_script(source)
            .map_err(|e| e.format(cx, &FormatOptions::default()));
        if gc_stress && result.is_ok() {
            Heap::run_gc(cx, GcType::Normal);
            Heap::run_gc(cx, GcType::Normal);
            let check = Rc::new(
                Source::new_for_string(
                    "<post-GC>",
                    Wtf8String::from_str("if (readAfterGc() !== 7) throw Error('lost closure');"),
                )
                .unwrap(),
            );
            result = cx
                .evaluate_script(check)
                .map_err(|e| e.format(cx, &FormatOptions::default()));
        }
        (result, cx.vm().jit_stats())
    });
    assert!(result.is_ok(), "script failed with jit={jit}: {result:?}");
    stats
}

fn differential(script: &str) -> JitStats {
    let disabled = run(script, false, false);
    assert_eq!(disabled.native_entries, 0);
    let enabled = run(script, true, false);
    assert!(enabled.native_entries > 0, "no JIT entry: {enabled:?}");
    assert!(enabled.native_instructions > 0, "no native instructions: {enabled:?}");
    enabled
}

fn with_test_context<R>(options: OptionsBuilder, f: impl FnOnce(Context) -> R) -> R {
    brimstone_serialized_heap::init();
    let cx = ContextBuilder::new()
        .set_options(Rc::new(options.build().unwrap()))
        .build()
        .unwrap();
    cx.execute_then_drop(f)
}

fn eval_checked(mut cx: Context, script: &str) {
    let source =
        Rc::new(Source::new_for_string("<jit test>", Wtf8String::from_str(script)).unwrap());
    if let Err(error) = cx.evaluate_script(source) {
        panic!("{}", error.format(cx, &FormatOptions::default()));
    }
}

#[test]
fn polymorphic_own_store_probe_matches_each_shape_and_falls_back_without_replay() {
    // The objects deliberately place `value` in different slots. The third
    // receiver shapes exercise the polymorphic own-data path, while a separate
    // hot writer creates transition receivers and the mixed site invokes a setter.
    // Setter call counts expose replay; equality
    // of plain data values alone cannot expose a repeated raw slot write.
    let mut phase_b_eligible_hits = 0;
    for polymorphic_probe in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_set_named_property_resume(true)
                .jit_polymorphic_own_store(polymorphic_probe),
            |mut cx| {
                eval_checked(
                    cx,
                    r#"
                const first = { value: null };
                const second = { padding: 1, value: null };
                let setterCalls = 0, setterValue;
                const accessor = { get value() { return setterValue; }, set value(v) {
                    setterCalls++;
                    setterValue = v;
                } };
                // This shape has room for another inline property, allowing
                // the cached transition path to succeed without growing.
                function writeFresh(target, value, n) {
                    let i = 0;
                    while (i < n) {
                        i++;
                        if (i < n) continue;
                        target.value = value;
                        return i;
                    }
                }
                const transitionWarm = { value: null };
                function makeTransitionReceiver() { return {}; }
                const transitionSource = makeTransitionReceiver();
                const transitionHit = makeTransitionReceiver();
                const transitionValue = {};
                if (writeFresh(transitionWarm, transitionValue, 200) !== 200 ||
                    writeFresh(transitionSource, transitionValue, 200) !== 200 ||
                    writeFresh(transitionHit, transitionValue, 200) !== 200)
                    throw Error('fresh writer warmup');
                function store(target, value) {
                    for (let i = 0; i < 1000; i++) target.value = value;
                    return target.value;
                }
                const a = {}, b = {}, c = {}, d = {};
                for (let i = 0; i < 8; i++) {
                    if (store(first, a) !== a) throw Error('first shape value');
                    if (store(second, b) !== b) throw Error('second shape value');
                    const before = setterCalls;
                    if (store(accessor, d) !== d || setterCalls - before !== 1000)
                        throw Error('accessor effect count');
                }
                if (first.value !== a || second.value !== b ||
                    transitionSource.value !== transitionValue ||
                    transitionHit.value !== transitionValue ||
                    accessor.value !== d || setterCalls !== 8000)
                    throw Error('final stored values or setter count');
            "#,
                );

                let mut stats = cx.vm().jit_stats();
                let backoff = cx.vm().jit_backoff_stats();
                assert!(stats.native_instructions > 0, "no native execution: {stats:?}");
                if !polymorphic_probe {
                    phase_b_eligible_hits =
                        backoff.set_named_property_vm_fast_poly_own_eligible_hits;
                    assert!(
                        phase_b_eligible_hits > 0,
                        "fixture never reached an eligible polymorphic own-data helper hit: {backoff:?}"
                    );
                }
                assert!(
                    backoff.set_named_property_vm_fast_transition_hits > 0,
                    "transition fallback was not observed: {backoff:?}"
                );
                assert!(
                    backoff.set_named_property_generic_calls > 0,
                    "generic helper path was not exercised: {backoff:?}"
                );
                if polymorphic_probe {
                    assert!(
                        backoff.native_polymorphic_own_store_hits > 0,
                        "probe did not take a polymorphic own-data hit: {backoff:?}"
                    );
                    assert!(
                        phase_b_eligible_hits > 0,
                        "Phase B eligibility baseline was not recorded"
                    );
                } else {
                    assert_eq!(
                        backoff.native_polymorphic_own_store_hits, 0,
                        "disabled probe ran: {backoff:?}"
                    );
                }

                // A collection after the store loop must preserve references held
                // in both differently-shaped receivers.
                Heap::run_gc(cx, GcType::Normal);
                eval_checked(
                    cx,
                    "if (first.value !== a || second.value !== b || transitionSource.value !== transitionValue || transitionHit.value !== transitionValue || accessor.value !== d || setterCalls !== 8000) throw Error('values after GC');",
                );
                stats = cx.vm().jit_stats();
                assert!(
                    stats.cache_invalidations > 0,
                    "GC did not invalidate JIT caches: {stats:?}"
                );
            },
        );
    }
}

#[test]
fn polymorphic_own_store_option_requires_jit_and_resume() {
    assert!(
        OptionsBuilder::new()
            .jit_polymorphic_own_store(true)
            .build()
            .is_err()
    );
    assert!(
        OptionsBuilder::new()
            .jit(true)
            .jit_polymorphic_own_store(true)
            .build()
            .is_err()
    );
    assert!(
        OptionsBuilder::new()
            .jit(true)
            .jit_set_named_property_resume(true)
            .jit_polymorphic_own_store(true)
            .build()
            .is_ok()
    );
}

#[test]
fn repeated_short_unsupported_exit_is_suppressed_and_retried() {
    let setup = r#"
        function run(note) { for (let i = 0; i < 2000; i++) note(i); }
        let calls = 0;
        function note(i) { if (i !== calls++) throw Error('skipped or repeated call'); }
    "#;
    let check = "calls = 0; run(note); if (calls !== 2000) throw Error('call count');";

    for profile in [false, true] {
        with_test_context(OptionsBuilder::new().jit(true).jit_stats(profile), |mut cx| {
            eval_checked(cx, setup);
            eval_checked(cx, check);

            let stats = cx.vm().jit_stats();
            let backoff = cx.vm().jit_backoff_stats();
            assert!(stats.unsupported_exits > 8 && stats.native_entries < 400, "{stats:?}");
            assert!(backoff.suppressed_entries > 1000 && backoff.retries > 1, "{backoff:?}");
            if !profile {
                assert!(cx.vm().jit_exit_profiles().is_empty());
                return;
            }

            let row = cx
                .vm()
                .jit_exit_profiles()
                .iter()
                .find(|row| row.opcode.starts_with("Call") && row.exits > 8)
                .expect("missing repeated call exit profile")
                .clone();
            assert_eq!(row.reason, 3);
            assert!(row.exit_pc > row.entry_pc);
            assert!(row.completed_bytecodes > 0 && row.completed_bytecodes <= 8 * row.exits);

            Heap::run_gc(cx, GcType::Normal);
            assert!(cx.vm().jit_stats().cache_invalidations > stats.cache_invalidations);
            eval_checked(cx, check);
            let profiles = cx.vm().jit_exit_profiles();
            let old = profiles
                .iter()
                .find(|old| old.code_id == row.code_id && old.exit_pc == row.exit_pc)
                .expect("lost exit profile after GC");
            assert_eq!(old.exits, row.exits);
            assert!(profiles.iter().any(|new| {
                new.code_id != row.code_id
                    && new.entry_pc == row.entry_pc
                    && new.exit_pc == row.exit_pc
                    && new.opcode == row.opcode
                    && new.reason == row.reason
            }));
        });
    }
}

#[test]
fn adaptive_backoff_recovers_after_same_entry_short_unsupported_exits() {
    // A one-iteration loop reaches the same unsupported Ret after no native
    // backedge. Increasing the trip count to two preserves the bytecode entry
    // and exit but makes a successful attempt execute one native backedge.
    let setup = r#"
        function recover(n) {
            let i = 0;
            while (i < n) {
                i++;
            }
            return i;
        }
    "#;
    let mut lag = [0_u64; 2];
    let mut suppressed_lag = [0_u64; 2];
    let mut admitted_lag = [0_u64; 2];
    let mut call_lag = [0_u64; 2];
    for (index, adaptive) in [false, true].into_iter().enumerate() {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_adaptive_backoff(adaptive),
            |mut cx| {
                eval_checked(cx, setup);
                for _ in 0..973 {
                    eval_checked(cx, "if (recover(1) !== 1) throw Error('short miss');");
                }
                let before = cx.vm().jit_stats();
                let before_backoff = cx.vm().jit_backoff_stats();
                let profiles = cx.vm().jit_exit_profiles();
                let row = profiles
                    .iter()
                    .find(|row| row.opcode == "Ret" && row.reason == 3)
                    .unwrap_or_else(|| panic!("short loop did not produce the expected Ret exit: {profiles:?}; {before:?}"));
                assert!(row.exits > 8 && row.completed_bytecodes <= 8 * row.exits, "{row:?}");
                let entry_pc = row.entry_pc;
                let code_id = row.code_id;
                let profile_backedges = row.native_backedges;
                assert!(before_backoff.suppressed_entries > 0, "{before_backoff:?}");

                // Each two-iteration call gives this entry exactly one backedge
                // opportunity. Stop at the first actual native backedge to
                // measure recovery lag instead of inferring a retry from policy.
                let mut recovered = false;
                for call in 1..=1400 {
                    eval_checked(cx, "if (recover(2) !== 2) throw Error('productive loop');");
                    let current = cx.vm().jit_backoff_stats();
                    if current.native_backedges > before_backoff.native_backedges {
                        // Count every suppressed candidate and every admitted
                        // native activation through the first productive one.
                        // A last-iteration activation can exit without a
                        // backedge, so admissions must be counted separately.
                        suppressed_lag[index] =
                            current.suppressed_entries - before_backoff.suppressed_entries;
                        admitted_lag[index] =
                            cx.vm().jit_stats().native_entries - before.native_entries;
                        call_lag[index] = call;
                        lag[index] = suppressed_lag[index] + admitted_lag[index];
                        recovered = true;
                        break;
                    }
                }
                assert!(recovered, "adaptive={adaptive}, no native backedge after input change");
                let after = cx.vm().jit_stats();
                assert!(after.native_entries > before.native_entries, "{before:?} -> {after:?}");
                assert!(
                    after.native_instructions > before.native_instructions,
                    "productive input did not execute native instructions: {before:?} -> {after:?}"
                );
                let recovered_row = cx
                    .vm()
                    .jit_exit_profiles()
                    .iter()
                    .find(|row| row.opcode == "Ret" && row.reason == 3)
                    .expect("recovery lost the original entry/exit profile");
                assert_eq!(recovered_row.entry_pc, entry_pc);
                assert_eq!(recovered_row.code_id, code_id, "entry was recompiled");
                assert!(
                    recovered_row.native_backedges > profile_backedges,
                    "same exit row did not record the productive backedge: {recovered_row:?}"
                );
                eprintln!(
                    "adaptive={adaptive}, recovery_opportunities={}, suppressed={}, admitted={}, calls={}, recovered_native_backedges={}",
                    lag[index],
                    suppressed_lag[index],
                    admitted_lag[index],
                    call_lag[index],
                    recovered_row.native_backedges - profile_backedges
                );
            },
        );
    }
    assert!(lag[0] > 0, "fixed recovery opportunities: {lag:?}");
    assert!(lag[1] > lag[0], "adaptive recovery opportunities: {lag:?}");
}

#[test]
fn rare_unsupported_exit_preserves_native_budget_progress() {
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            function run(note) {
                let total = 0;
                for (let i = 0; i < 10000; i++) {
                    total += i;
                    if (i >= 9999) note(i);
                }
                return total;
            }
            let calls = 0;
            function note(i) { if (i !== 9999) throw Error('wrong call'); calls++; }
            if (run(note) !== 49995000 || calls !== 1) throw Error('numeric loop');
        "#,
        );
        let stats = cx.vm().jit_stats();
        assert!(stats.native_instructions > 10000 && stats.budget_exits > 1, "{stats:?}");
        assert!(
            cx.vm()
                .jit_exit_profiles()
                .iter()
                .any(|row| { row.reason == 3 && row.opcode.starts_with("Call") && row.exits == 1 })
        );
        assert_eq!(cx.vm().jit_backoff_stats().suppressed_entries, 0);
    });
}

#[test]
fn unsupported_loop_entry_is_rejected_without_disabling_other_entries_in_function() {
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            function mixedEntries(object, unsupported) {
                let i = 0, total = 0;
                if (unsupported) {
                    // The loop header starts at GetNamedProperty. This offset
                    // must be rejected before the other loop in this function runs.
                    while (object.limit > i) i++;
                } else {
                    // This distinct header starts at LoadImmediate and remains eligible.
                    while (i < 2000) { total += i; i++; }
                }
                return total;
            }
            if (mixedEntries({ limit: 2000 }, true) !== 0) throw Error('unsupported loop');
        "#,
        );

        let unsupported = cx.vm().jit_stats();
        assert_eq!(
            unsupported.native_entries, 0,
            "unsupported loop entered native code: {unsupported:?}"
        );
        assert_eq!(
            unsupported.rejected_compilations, 1,
            "unsupported entry was not rejected once: {unsupported:?}"
        );

        eval_checked(cx, "if (mixedEntries({}, false) !== 1999000) throw Error('supported loop');");
        let mixed = cx.vm().jit_stats();
        assert!(mixed.native_entries > 0, "supported loop entry was disabled: {mixed:?}");
        assert!(
            mixed.native_instructions > 0,
            "supported loop made no native progress: {mixed:?}"
        );
        assert_eq!(
            mixed.rejected_compilations, 1,
            "other entry was poisoned by rejection: {mixed:?}"
        );
    });
}

#[test]
fn backedge_entry_handles_fused_loops_and_call_returns() {
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            function plain(x) { return x + 1; }
            function callLoop() {
                let total = 0;
                for (let i = 0; i < 2000; i++) total += plain(i);
                return total;
            }
            if (callLoop() !== 2001000) throw Error('call return');
        "#,
        );
        let calls = cx.vm().jit_stats();
        assert!(calls.native_entries > 0 && calls.unsupported_exits > 0, "{calls:?}");
        assert_eq!(calls.rejected_compilations, 0, "non-loop entry attempted: {calls:?}");

        eval_checked(
            cx,
            r#"
            function fused() {
                let i = 0, total = 0;
                do { total += i; i++; } while (i < 10000);
                return total;
            }
            if (fused() !== 49995000) throw Error('fused backedge');
        "#,
        );
        let fused = cx.vm().jit_stats();
        assert!(fused.budget_exits > calls.budget_exits, "{fused:?}");
        assert!(fused.native_instructions - calls.native_instructions > 10000, "{fused:?}");
    });
}

#[test]
fn hot_loop_osr_and_budget() {
    let stats = differential(
        r#"
        function sum() {
            let n = 0;
            for (let i = 0; i < 10000; i++) n += i;
            return n;
        }
        if (sum() !== 49995000) throw Error('sum');
        function countdown() {
            let n = 0;
            for (let i = 20; i > -20; i--) n += i;
            return n;
        }
        if (countdown() !== 20) throw Error('negative countdown');
    "#,
    );
    assert!(stats.osr_entries > 0, "no OSR: {stats:?}");
    assert!(stats.budget_exits > 0, "no budget exit: {stats:?}");
}

#[test]
fn wide_and_extra_wide_immediates_in_native_loop() {
    let script = r#"
        function wide() {
            let x = 0;
            for (let i = 0; i < 5000; i++) {
                x += 1000;
                x -= 1000;
                x += 50000;
                x -= 49999;
            }
            return x;
        }
        if (wide() !== 5000) throw Error('wide operands');
    "#;
    brimstone_serialized_heap::init();
    let options = Rc::new(
        OptionsBuilder::new()
            .print_bytecode(true)
            .dump_buffer(Some(Mutex::new(String::new())))
            .build()
            .unwrap(),
    );
    let cx = ContextBuilder::new()
        .set_options(options.clone())
        .build()
        .unwrap();
    let source =
        Rc::new(Source::new_for_string("<wide test>", Wtf8String::from_str(script)).unwrap());
    let result = cx.execute_then_drop(|mut cx| {
        cx.evaluate_script(source)
            .map_err(|e| e.format(cx, &FormatOptions::default()))
    });
    assert!(result.is_ok(), "bytecode run failed: {result:?}");
    let dump = options.dump_buffer().unwrap().clone();
    for (width, value) in [
        ("Wide", "1000"),
        ("ExtraWide", "50000"),
        ("ExtraWide", "49999"),
    ] {
        assert!(
            dump.lines()
                .any(|line| line.contains(&format!("LoadImmediate ({width})"))
                    && line.ends_with(&format!(", {value}"))),
            "missing {width} immediate {value}: {dump}"
        );
    }
    let stats = differential(script);
    assert!(stats.budget_exits > 0, "loop did not run to its native budget: {stats:?}");
}

#[test]
fn boolean_branch_both_directions() {
    for (flag, expected) in [("true", 200), ("false", -200)] {
        let script = format!(
            r#"
            function run(flag) {{
                let total = 0;
                for (let i = 0; i < 200; i++) {{
                    if (flag) total += 1; else total -= 1;
                }}
                return total;
            }}
            if (run({flag}) !== {expected}) throw Error('branch');
        "#
        );
        differential(&script);
    }
}

#[test]
fn overflow_and_type_guards_preserve_operands_and_effects() {
    let stats = differential(
        r#"
        let calls = 0;
        const obj = { get valueOf() { calls++; return function() { calls++; return 3; }; } };
        function test() {
            let x = 0;
            for (let i = 0; i < 100; i++) {
                if (i === 70) x = 2147483647;
                if (i === 72) x = obj;
                x += 1;
            }
            return x;
        }
        if (test() !== 31 || calls !== 2) throw Error('coercion or overflow: ' + calls);
        function overflow() {
            let x = 2147483600;
            for (let i = 0; i < 100; i++) x += 1;
            return x;
        }
        if (overflow() !== 2147483700) throw Error('overflow');
        let caught = false;
        try {
            let x = 0;
            for (let i = 0; i < 100; i++) { if (i === 70) x = Symbol(); x += 1; }
        } catch (e) { caught = e instanceof TypeError; }
        if (!caught) throw Error('missing Symbol TypeError');
    "#,
    );
    assert!(stats.guard_exits > 0, "no guard exit: {stats:?}");
}

#[test]
fn hot_loop_type_guards_execute_coercion_once() {
    for case in [
        "let calls = 0; const x = { get valueOf() { calls++; return function() { calls++; return 2; }; } }; if (add(x) !== 32 || calls !== 2) throw Error('object');",
        "let r = add('x'); if (r.length !== 31 || r[0] !== 'x') throw Error('string');",
        "let caught = false; try { add(Symbol()); } catch (e) { caught = e instanceof TypeError; } if (!caught) throw Error('symbol');",
        "if (add(-0) !== 30) throw Error('negative zero');",
        "if (!Number.isNaN(add(NaN))) throw Error('NaN');",
    ] {
        let script = format!(
            r#"
            function add(value) {{
                let x = 0;
                for (let i = 0; i < 100; i++) {{
                    if (i >= 70) {{ if (i < 71) x = value; }}
                    x += 1;
                }}
                return x;
            }}
            if (add(0) !== 30) throw Error('warmup');
            {case}
        "#
        );
        let stats = differential(&script);
        assert!(stats.guard_exits > 0, "no type guard for {case}: {stats:?}");
    }
}

#[test]
fn unsupported_calls_exceptions_recursion_and_generators() {
    differential(
        r#"
        let calls = 0, finallyCount = 0;
        function rec(n) { return n === 0 ? 0 : 1 + rec(n - 1); }
        function* gen() {
            for (let i = 0; i < 100; i++) {
                try {
                    calls++;
                    if (i === 50) throw 7;
                    yield rec(2);
                } catch (e) { yield e; }
                finally { finallyCount++; }
            }
        }
        let total = 0;
        for (const x of gen()) total += x;
        if (total !== 205 || calls !== 100 || finallyCount !== 100) throw Error('generator');
    "#,
    );
}

#[test]
fn gc_safepoints_keep_live_objects_and_invalidate_cache() {
    let script = r#"
        let readAfterGc;
        function outer() {
            let obj = { value: 7 };
            function read() { return obj.value; }
            readAfterGc = read;
            let total = 0;
            for (let i = 0; i < 6000; i++) total += i;
            for (let i = 0; i < 6000; i++) total += i;
            return total + read();
        }
        if (outer() !== 35994007) throw Error('GC live values');
    "#;
    let disabled = run(script, false, false);
    assert_eq!(disabled.native_entries, 0);
    let stats = run(script, true, true);
    assert!(
        stats.native_entries > 0 && stats.native_instructions > 0,
        "no native execution: {stats:?}"
    );
    assert!(stats.gc_safepoints > 0, "no GC safepoint: {stats:?}");
    assert!(stats.cache_invalidations > 0, "no cache invalidation: {stats:?}");
}

#[test]
fn managed_heap_grow_preserves_live_values_and_jit_reentry() {
    for jit in [false, true] {
        brimstone_serialized_heap::init();
        let options = OptionsBuilder::new()
            .jit(jit)
            .jit_stats(jit)
            .min_heap_size(4 * 1024 * 1024)
            .max_heap_size(32 * 1024 * 1024)
            .build()
            .unwrap();
        let cx = ContextBuilder::new()
            .set_options(Rc::new(options))
            .build()
            .unwrap();
        let result = cx.execute_then_drop(|mut cx| -> Result<_, String> {
            fn eval(mut cx: Context, script: &str) -> Result<(), String> {
                let source = Rc::new(
                    Source::new_for_string("<grow test>", Wtf8String::from_str(script)).unwrap(),
                );
                cx.evaluate_script(source)
                    .map_err(|e| e.format(cx, &FormatOptions::default()))
            }
            eval(
                cx,
                r#"
                function hot() { let n = 0; for (let i = 0; i < 10000; i++) n += i; return n; }
                let saved = (() => { let obj = { value: 41 }; return () => obj.value + 1; })();
                if (hot() !== 49995000 || saved() !== 42) throw Error('before grow');
            "#,
            )?;
            let before_size = cx.heap.heap_size();
            let before_stats = cx.vm().jit_stats();
            eval(
                cx,
                r#"
                let retained = [];
                for (let i = 0; i < 80; i++) {
                    let a = [];
                    for (let j = 0; j < 8192; j++) a.push(j);
                    retained.push(a);
                }
            "#,
            )?;
            let grown_size = cx.heap.heap_size();
            let grown_stats = cx.vm().jit_stats();
            eval(
                cx,
                r#"
                if (saved() !== 42 || retained.length !== 80 || retained[79][8191] !== 8191)
                    throw Error('live values after grow');
                if (hot() !== 49995000) throw Error('after grow');
            "#,
            )?;
            Ok((before_size, grown_size, before_stats, grown_stats, cx.vm().jit_stats()))
        });
        let (before, after, warm, grown, final_stats) =
            result.unwrap_or_else(|e| panic!("jit={jit}: {e}"));
        assert!(after > before, "managed heap did not grow: {before} -> {after}");
        if jit {
            assert!(warm.native_instructions > 0, "no native warmup: {warm:?}");
            assert!(
                grown.cache_invalidations > warm.cache_invalidations,
                "no cache invalidation: {grown:?}"
            );
            assert!(
                final_stats.compilations > grown.compilations
                    && final_stats.native_instructions > grown.native_instructions,
                "no compilation and native execution after grow: {grown:?} -> {final_stats:?}"
            );
        } else {
            assert_eq!(final_stats.native_entries, 0);
        }
    }
}

#[test]
fn direct_gc_helper_preserves_live_values_and_type_guards() {
    let script = r#"
        let calls = 0;
        const obj = { get valueOf() { calls++; return function() { calls++; return 2; }; } };
        function add(x) { for (let i = 0; i < 100; i++) x += 1; return x; }
        function run() {
            let retained = { value: 41 };
            function read() { return retained.value + 1; }
            let sum = 0;
            for (let i = 0; i < 10000; i++) sum += i;
            if (sum !== 49995000 || read() !== 42) throw Error('direct GC');
            if (add(0) !== 100 || add(obj) !== 102 || calls !== 2) throw Error('coercion');
            let str = add('x');
            if (str.length !== 101 || str[0] !== 'x') throw Error('string');
            let caught = false;
            try { add(Symbol()); } catch (e) { caught = e instanceof TypeError; }
            if (!caught) throw Error('Symbol');
            let x = 2147483600;
            for (let i = 0; i < 100; i++) x += 1;
            if (x !== 2147483700 || read() !== 42) throw Error('overflow or closure');
        }
        run();
    "#;
    assert_eq!(run(script, false, false).native_entries, 0);
    brimstone_serialized_heap::init();
    let options = OptionsBuilder::new()
        .jit(true)
        .jit_stats(true)
        .jit_direct_gc_stress(true)
        .build()
        .unwrap();
    let cx = ContextBuilder::new()
        .set_options(Rc::new(options))
        .build()
        .unwrap();
    let source =
        Rc::new(Source::new_for_string("<direct GC test>", Wtf8String::from_str(script)).unwrap());
    let (result, stats) = cx.execute_then_drop(|mut cx| {
        let result = cx
            .evaluate_script(source)
            .map_err(|e| e.format(cx, &FormatOptions::default()));
        (result, cx.vm().jit_stats())
    });
    assert!(result.is_ok(), "direct GC script failed: {result:?}");
    assert!(
        stats.native_instructions > 0 && stats.direct_gc_calls > 1 && stats.gc_safepoints > 1,
        "no repeated native GC: {stats:?}"
    );
    assert!(
        stats.cache_invalidations > 0 && stats.compilations > 1,
        "no cache invalidation and recompilation: {stats:?}"
    );
    assert!(stats.guard_exits > 0, "no type or overflow guard: {stats:?}");
}

#[test]
fn direct_gc_options_require_jit_and_exclude_trampoline_stress() {
    assert!(
        OptionsBuilder::new()
            .jit_direct_gc_stress(true)
            .build()
            .is_err()
    );
    assert!(
        OptionsBuilder::new()
            .jit(true)
            .jit_gc_stress(true)
            .jit_direct_gc_stress(true)
            .build()
            .is_err()
    );
}

#[test]
fn native_named_stores_keep_inline_and_external_values_across_gc() {
    let setup = r#"
        let inline = { value: 0 };
        // A one-property literal reserves one inline slot. The extra property
        // is therefore stored in the external named-properties array.
        let external = { first: 0 };
        external.value = 0;
    "#;
    let after_gc = r#"
        if (inline.value.n !== 41 || external.value.n !== 42 || external.first !== 0)
            throw Error('bad property storage after GC');
    "#;

    for (jit, direct_gc) in [(false, false), (true, false), (true, true)] {
        let options = OptionsBuilder::new()
            .jit(jit)
            .jit_stats(jit)
            .jit_direct_gc_stress(direct_gc);
        with_test_context(options, |mut cx| {
            eval_checked(cx, setup);

            for (receiver, value) in [("inline", 41), ("external", 42)] {
                let before = cx.vm().jit_backoff_stats();
                let before_jit = cx.vm().jit_stats();
                eval_checked(
                    cx,
                    &format!(
                        // Give each receiver a separate SetNamedProperty cache.
                        "(function(obj, value) {{ for (let i = 0; i < 4000; i++) obj.value = value; }})({receiver}, {{n: {value}}});"
                    ),
                );
                let after = cx.vm().jit_backoff_stats();
                let after_jit = cx.vm().jit_stats();
                let hits =
                    after.native_set_named_property_hits - before.native_set_named_property_hits;
                if jit {
                    assert!(hits > 1000, "{receiver} store was not native: {after:?}");
                    assert!(after_jit.budget_exits > before_jit.budget_exits, "{after_jit:?}");
                    if direct_gc {
                        assert!(
                            after_jit.direct_gc_calls > before_jit.direct_gc_calls,
                            "{after_jit:?}"
                        );
                        assert!(
                            after_jit.cache_invalidations > before_jit.cache_invalidations,
                            "{after_jit:?}"
                        );
                    }
                } else {
                    assert_eq!(hits, 0);
                }
            }
            Heap::run_gc(cx, GcType::Normal);
            eval_checked(cx, after_gc);
        });
    }
}

#[test]
fn native_named_store_misses_preserve_descriptor_and_call_effects() {
    let setup = r#"
        let own = { value: 0 };
        let setterCalls = 0, proxyCalls = 0;
        let access = { set value(v) {
            if (v !== setterCalls++) throw Error('setter order');
        } };
        let proxy = new Proxy({}, {
            set(target, key, value, receiver) {
                if (key !== 'value' || value !== proxyCalls++ || receiver !== proxy)
                    throw Error('trap order or receiver');
                return true;
            }
        });
        function writeOwn(obj, n) { for (let i = 0; i < n; i++) obj.value = i; }
        function writeAccessor(obj) { for (let i = 0; i < 2000; i++) obj.value = i; }
        function writeProxy(obj) { for (let i = 0; i < 2000; i++) obj.value = i; }
        function writeStrict(obj, n) {
            'use strict';
            for (let i = 0; i < n; i++) obj.value = i;
        }
        writeOwn(own, 2000);
        writeStrict(own, 2000);
        if (own.value !== 1999) throw Error('initial own store');
    "#;
    let exercise = r#"
        Object.defineProperty(own, 'value', { writable: false });
        writeOwn(own, 1999);
        if (own.value !== 1999) throw Error('non-writable data property changed');
        let threw = false;
        try { writeStrict(own, 2000); } catch (e) { threw = e instanceof TypeError; }
        if (!threw || own.value !== 1999) throw Error('strict data property store');
        writeAccessor(access);
        writeProxy(proxy);
        if (setterCalls !== 2000 || proxyCalls !== 2000) throw Error('side-effect count');
    "#;

    for jit in [false, true] {
        with_test_context(OptionsBuilder::new().jit(jit).jit_stats(jit), |mut cx| {
            eval_checked(cx, setup);
            let before = cx.vm().jit_backoff_stats();
            eval_checked(cx, exercise);
            let after = cx.vm().jit_backoff_stats();
            if jit {
                assert!(before.native_set_named_property_hits > 1000, "{before:?}");
                assert_eq!(
                    before.native_set_named_property_hits,
                    after.native_set_named_property_hits
                );
                assert!(after.property_cache_misses > before.property_cache_misses, "{after:?}");
                assert!(after.suppressed_entries - before.suppressed_entries > 3000, "{after:?}");
                assert!(after.retries > before.retries, "{after:?}");
                assert!(cx.vm().jit_exit_profiles().iter().any(|row| {
                    row.reason == 6 && row.opcode == "SetNamedProperty" && row.exits > 8
                }));
            } else {
                assert_eq!(after.native_set_named_property_hits, 0);
                assert_eq!(after.property_cache_misses, 0);
            }
        });
    }
}

#[test]
fn generated_named_store_route_handles_reentry_throw_gc_and_wide_offsets() {
    for (jit, resume, combined) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, true, true),
    ] {
        with_test_context(
            OptionsBuilder::new()
                .jit(jit)
                .jit_stats(jit)
                .jit_set_named_property_resume(resume)
                .jit_set_named_property_combined(combined)
                .jit_direct_gc_stress(jit),
            |mut cx| {
                let mut script = String::from(
                    "let target = { value: 0 }; let calls = 0;\nfunction write(obj, value) {\n",
                );
                // Put the receiver operand beyond the one-byte register range and
                // keep a real backedge inside this writer so its store can be native.
                for i in 0..140 {
                    script.push_str(&format!("let pad{i} = {i};\n"));
                }
                script.push_str(
                    r#"
                let receiver = obj;
                for (let i = 0; i < 40; i++) receiver.value = value;
                if (pad0 + pad139 < 0) throw Error('wide frame slots');
                }
                for (let i = 0; i < 40; i++) write(target, i);
                if (target.value !== 39) throw Error('warm store');

                let reentered = false;
                let sentinels = new WeakMap();
                let accessor = {};
                Object.defineProperty(accessor, 'value', { set(v) {
                    calls++;
                    if (calls === 1) return;
                    reentered = true;
                    write(target, v + 1);
                    let sentinel = { marker: 1 };
                    sentinels.set(sentinel, v);
                    throw sentinel;
                }});
                let caught = null, finalized = 0;
                try {
                    write(accessor, 7);
                } catch (e) {
                    caught = e;
                } finally {
                    finalized++;
                }
                if (sentinels.get(caught) !== 7 || caught.marker !== 1 || calls !== 2
                    || !reentered || finalized !== 1 || target.value !== 8)
                    throw Error('reentrant throw/finally');
                "#,
                );
                eval_checked(cx, &script);

                let stats = cx.vm().jit_stats();
                let backoff = cx.vm().jit_backoff_stats();
                if !jit {
                    assert_eq!(stats.native_entries, 0);
                    assert_eq!(backoff.property_cache_misses, 0);
                    return;
                }
                assert!(stats.native_entries > 0, "no generated route entry: {stats:?}");
                assert!(backoff.native_set_named_property_hits > 0, "no native store: {backoff:?}");
                assert!(
                    backoff.set_named_property_vm_fast_hits > 0,
                    "generated route never reached the VM fast path: {backoff:?}"
                );
                assert!(
                    backoff.set_named_property_slow_calls > 0,
                    "generated route never reached the effectful helper: {backoff:?}"
                );
                assert!(
                    backoff.set_named_property_reentrant_calls > 0,
                    "same-writer nested helper did not run: {backoff:?}"
                );
                assert_eq!(backoff.set_named_property_throws, 1, "{backoff:?}");
                assert_eq!(backoff.set_named_property_post_throw_gc, 1, "{backoff:?}");
                let profiles = cx.vm().jit_exit_profiles();
                let throw_exit = profiles.iter().find(|row| row.reason == 7).unwrap();
                assert_eq!(throw_exit.opcode, "SetNamedProperty");
                assert!(throw_exit.exit_pc - throw_exit.instruction_pc > 5, "{throw_exit:?}");
                if !resume {
                    assert!(
                        profiles.iter().any(|row| {
                            row.reason == 6
                                && row.code_id == throw_exit.code_id
                                && row.instruction_pc == throw_exit.instruction_pc
                        }),
                        "missing Phase A completion at the throwing native site: {profiles:?}"
                    );
                } else {
                    assert!(backoff.set_named_property_resumes > 0, "{backoff:?}");
                }
            },
        );
    }
}

#[test]
fn named_store_resume_reaches_second_helper_in_same_activation() {
    let setup = r#"
        function write(o, n) {
            for (let i = 0; i < n; i++) {
                o.first = i;
                o.second = i;
            }
        }
        let own = { first: -1, second: -1 };
        write(own, 80);
        let first = 0, second = 0, reentries = 0, finalized = 0;
        let nestedFirst = 0, nestedSecond = 0;
        let nestedReceiver = {
            set first(i) {
                if (i !== nestedFirst++) throw Error('nested first order');
            },
            set second(i) {
                if (i !== nestedSecond++) throw Error('nested second order');
            }
        };
        let thrown = { marker: 47 };
        let receiver = {
            set first(i) {
                if (i !== first++ || first !== second + 1) throw Error('first store order');
                if (i === 2) {
                    reentries++;
                    write(nestedReceiver, 4);
                }
            },
            set second(i) {
                if (i !== second++ || first !== second) throw Error('second store order');
                if (i === 4) throw thrown;
            }
        };
    "#;
    let exercise = r#"
        let caught;
        try { write(receiver, 200); }
        catch (e) { caught = e; }
        finally { finalized++; }
        if (caught !== thrown || first !== 5 || second !== 5 || reentries !== 1
            || finalized !== 1 || nestedFirst !== 4 || nestedSecond !== 4
            || own.first !== 79 || own.second !== 79)
            throw Error('reentrant write/throw effects');
    "#;
    for (jit, resume, combined) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, true, true),
    ] {
        with_test_context(
            OptionsBuilder::new()
                .jit(jit)
                .jit_stats(jit)
                .jit_set_named_property_resume(resume)
                .jit_set_named_property_combined(combined),
            |mut cx| {
                eval_checked(cx, setup);
                eval_checked(cx, exercise);
                let stats = cx.vm().jit_backoff_stats();
                let exits = cx.vm().jit_exit_profiles();
                if !jit {
                    assert_eq!(cx.vm().jit_stats().native_entries, 0);
                    return;
                }
                assert!(stats.set_named_property_slow_calls > 0, "{stats:?}");
                assert_eq!(stats.set_named_property_throws, u64::from(resume), "{stats:?}");
                assert_eq!(
                    exits
                        .iter()
                        .filter(|row| row.reason == 7)
                        .map(|row| row.exits)
                        .sum::<u64>(),
                    u64::from(resume),
                    "{exits:?}"
                );
                if resume {
                    // Loop-header entry is the only native entry. A throw from the second
                    // store proves that this activation continued past the first setter.
                    assert!(stats.set_named_property_resumes > 1, "{stats:?}");
                    assert!(stats.set_named_property_reentrant_calls > 0, "{stats:?}");
                    assert!(
                        exits.iter().any(|row| {
                            row.reason == 7
                                && row.opcode == "SetNamedProperty"
                                && row.instruction_pc > row.entry_pc
                                && row.exit_pc > row.instruction_pc
                                && row.completed_bytecodes > 4
                        }),
                        "{exits:?}"
                    );
                } else {
                    assert_eq!(stats.set_named_property_resumes, 0);
                    assert!(
                        exits
                            .iter()
                            .any(|row| { row.reason == 6 && row.opcode == "SetNamedProperty" }),
                        "{exits:?}"
                    );
                }
            },
        );
    }
}

#[test]
fn named_store_with_return_successor_completes_without_resuming() {
    let script = r#"
        function write(o, n) {
            let i = 0;
            while (i < n) {
                i++;
                if (i < n) continue;
                o.value = i;
                return i;
            }
            return 0;
        }
        let stores = 0;
        const receiver = { set value(v) {
            if (v !== 200 || stores++ !== 0) throw Error('store effect');
        } };
        if (write(receiver, 200) !== 200 || stores !== 1) throw Error('caller result');
    "#;
    for (jit, resume, combined) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, true, true),
    ] {
        with_test_context(
            OptionsBuilder::new()
                .jit(jit)
                .jit_stats(jit)
                .jit_set_named_property_resume(resume)
                .jit_set_named_property_combined(combined),
            |mut cx| {
                eval_checked(cx, script);
                let backoff = cx.vm().jit_backoff_stats();
                if !jit {
                    assert_eq!(cx.vm().jit_stats().native_entries, 0);
                    return;
                }

                assert!(cx.vm().jit_stats().native_entries > 0);
                assert_eq!(backoff.set_named_property_resumes, 0, "{backoff:?}");
                assert_eq!(backoff.set_named_property_resume_invalidations, 0, "{backoff:?}");
                let exits = cx.vm().jit_exit_profiles();
                let completed = exits
                    .iter()
                    .filter(|row| row.reason == 6 && row.opcode == "SetNamedProperty")
                    .map(|row| row.exits)
                    .sum::<u64>();
                assert_eq!(completed, 1, "{exits:?}");
                assert!(
                    exits.iter().any(|row| {
                        row.reason == 6
                            && row.opcode == "SetNamedProperty"
                            && row.exit_pc > row.instruction_pc
                            && row.completed_bytecodes > 0
                    }),
                    "{exits:?}"
                );
            },
        );
    }
}

#[test]
fn native_named_store_hit_at_budget_boundary_preserves_progress() {
    let script = r#"
        function write(receiver, n) {
            let total = 0;
            for (let i = 0; i < n; i++) {
                total += i;
                receiver.value = i;
            }
            return total;
        }
        const receiver = { value: 0 };
        if (write(receiver, 1800) !== 1619100) throw Error('caller result');
        if (receiver.value !== 1799) throw Error('own store value');
    "#;
    for combined in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_set_named_property_resume(true)
                .jit_set_named_property_combined(combined),
            |mut cx| {
                eval_checked(cx, script);
                let backoff = cx.vm().jit_backoff_stats();
                assert!(backoff.native_set_named_property_hits > 0, "{backoff:?}");
                let exits = cx.vm().jit_exit_profiles();
                assert!(
                    exits.iter().any(|row| {
                        row.reason == 2
                            && row.opcode == "Inc"
                            && row.completed_bytecodes == 1024 * row.exits
                    }),
                    "{exits:?}"
                );
                assert!(
                    exits.iter().any(|row| {
                        row.reason == 3 && row.opcode == "Ret" && row.completed_bytecodes > 0
                    }),
                    "terminal Ret was not reported as unsupported: {exits:?}"
                );
            },
        );
    }
}

#[test]
fn named_store_resume_accounts_for_last_budget_slot_and_backoff() {
    let script = r#"
        function write(obj, n) {
            let total = 0;
            for (let i = 0; i < n; i++) {
                total += i;
                obj.value = i;
            }
            return total;
        }
        let calls = 0;
        let receiver = { set value(v) {
            if (v !== calls++) throw Error('store order');
        } };
        if (write(receiver, 1800) !== 1619100 || calls !== 1800)
            throw Error('missing sum or store');
    "#;
    for (resume, combined) in [(false, false), (true, false), (true, true)] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_set_named_property_resume(resume)
                .jit_set_named_property_combined(combined),
            |mut cx| {
                eval_checked(cx, script);
                let jit = cx.vm().jit_stats();
                let backoff = cx.vm().jit_backoff_stats();
                if resume {
                    // Six native opcodes per iteration. The store is the fourth,
                    // so it consumes the last unit of a 1024-bytecode activation.
                    assert!(backoff.set_named_property_resume_budget_exits > 0, "{backoff:?}");
                    assert!(backoff.set_named_property_resumes > 1000, "{backoff:?}");
                    assert!(jit.native_instructions > 9000, "{jit:?}");
                    assert_eq!(backoff.suppressed_entries, 0, "{backoff:?}");
                    assert_eq!(backoff.retries, 0, "{backoff:?}");
                    let exits = cx.vm().jit_exit_profiles();
                    assert!(
                        exits.iter().any(|row| {
                            row.reason == 6
                                && row.opcode == "SetNamedProperty"
                                && row.exit_pc > row.instruction_pc
                                && row.completed_bytecodes == 1024 * row.exits
                        }),
                        "{exits:?}"
                    );
                } else {
                    assert_eq!(backoff.set_named_property_resumes, 0);
                    assert_eq!(backoff.set_named_property_resume_budget_exits, 0);
                    assert!(backoff.suppressed_entries > 1000, "{backoff:?}");
                    assert!(backoff.retries > 1, "{backoff:?}");
                    assert!(cx.vm().jit_exit_profiles().iter().any(|row| {
                        row.reason == 6
                            && row.opcode == "SetNamedProperty"
                            && row.completed_bytecodes == 4 * row.exits
                    }));
                }
            },
        );
    }
}

#[test]
fn named_store_resume_uses_after_pc_when_successful_setter_collects() {
    let script = r#"
        function write(o, n) {
            let sum = 0;
            for (let i = 0; i < n; i++) {
                o.value = i;
                sum += i;
            }
            return sum;
        }
        let calls = 0;
        let receiver = { set value(v) {
            if (v !== calls++) throw Error('store order');
            if (v === 40) gc.run();
        } };
        if (write(receiver, 200) !== 19900 || calls !== 200)
            throw Error('incorrect continuation after moving GC');
    "#;
    for (jit, resume, combined) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, true, true),
    ] {
        with_test_context(
            OptionsBuilder::new()
                .jit(jit)
                .jit_stats(jit)
                .jit_set_named_property_resume(resume)
                .jit_set_named_property_combined(combined)
                .serialized_heap(None)
                .expose_gc(true),
            |mut cx| {
                eval_checked(cx, script);
                let backoff = cx.vm().jit_backoff_stats();
                if resume {
                    assert_eq!(backoff.set_named_property_resume_invalidations, 1, "{backoff:?}");
                    assert!(backoff.set_named_property_resumes > 0, "{backoff:?}");
                    assert!(cx.vm().jit_stats().cache_invalidations > 0);
                    assert!(cx.vm().jit_exit_profiles().iter().any(|row| {
                        row.reason == 6
                            && row.opcode == "SetNamedProperty"
                            && row.exit_pc > row.instruction_pc
                            && row.completed_bytecodes > 3
                    }));
                } else {
                    assert_eq!(backoff.set_named_property_resume_invalidations, 0);
                }
            },
        );
    }
}

#[test]
fn named_store_resume_is_invalidated_by_nested_jit_cache_eviction() {
    let mut script = String::from(
        r#"
        function write(receiver, n) {
            let sum = 0;
            for (let i = 0; i < n; i++) {
                receiver.value = i;
                sum += i;
            }
            return sum;
        }
    "#,
    );
    for index in 0..17 {
        script.push_str(&format!(
            "function worker{index}() {{ let sum = 0; for (let i = 0; i < 100; i++) sum += i; return sum; }}\n"
        ));
    }
    script.push_str(
        r#"
        let stores = 0;
        const receiver = { set value(v) {
            if (v !== stores++) throw Error('store repeated or skipped');
            if (v === 40) {
    "#,
    );
    for index in 0..17 {
        script.push_str(&format!(
            "            if (worker{index}() !== 4950) throw Error('nested loop {index}');\n"
        ));
    }
    script.push_str(
        r#"
            }
        } };
        if (write(receiver, 80) !== 3160 || stores !== 80) throw Error('caller effects');
    "#,
    );

    for combined in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_set_named_property_resume(true)
                .jit_set_named_property_combined(combined)
                .min_heap_size(16 * 1024 * 1024)
                .max_heap_size(16 * 1024 * 1024),
            |mut cx| {
                eval_checked(cx, &script);
                let backoff = cx.vm().jit_backoff_stats();
                assert_eq!(backoff.set_named_property_resume_invalidations, 1, "{backoff:?}");
                assert!(backoff.set_named_property_resumes > 0, "{backoff:?}");
                let jit = cx.vm().jit_stats();
                assert!(jit.compilations >= 18, "{jit:?}");
                assert_eq!(jit.cache_invalidations, 0, "{jit:?}");
                let exits = cx.vm().jit_exit_profiles();
                let completed = exits
                    .iter()
                    .filter(|row| row.reason == 6 && row.opcode == "SetNamedProperty")
                    .map(|row| row.exits)
                    .sum::<u64>();
                assert_eq!(completed, 1, "{exits:?}");
            },
        );
    }
}

#[test]
fn own_read_tiers_preserve_fallback_effects_and_gc_references() {
    for tier in [JitReadTier::Own, JitReadTier::OwnNull] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_read_tier(Some(tier)),
            |mut cx| {
                eval_checked(
                    cx,
                    r#"
                    function readValue(o) {
                        let result;
                        for (let i = 0; i < 1100; i++) result = o.value;
                        return result;
                    }
                    const sentinel = {};
                    // Put the GC pointer after several inline properties to
                    // exercise reads from external named-property storage too.
                    const data = { a: 1, b: 2, c: 3, d: 4, value: sentinel };
                    if (readValue(data) !== sentinel) throw Error('own data hit');

                    let getterCalls = 0;
                    const accessor = { get value() { getterCalls++; return 9; } };
                    if (readValue(accessor) !== 9 || getterCalls !== 1100)
                        throw Error('getter replayed or skipped');

                    let trapCalls = 0;
                    const proxy = new Proxy({}, { get(_target, key) {
                        if (key === 'value') trapCalls++;
                        return 11;
                    } });
                    if (readValue(proxy) !== 11 || trapCalls !== 1100)
                        throw Error('proxy trap replayed or skipped');

                    let throwCalls = 0;
                    const throwing = { get value() { throwCalls++; throw 13; } };
                    for (let i = 0; i < 1100; i++) {
                        try { readValue(throwing); throw Error('missing throw'); }
                        catch (error) { if (error !== 13) throw error; }
                    }
                    if (throwCalls !== 1100) throw Error('throwing getter replayed');

                    function readAfterGc() { return readValue(data); }
                    "#,
                );
                Heap::run_gc(cx, GcType::Normal);
                eval_checked(
                    cx,
                    "if (readAfterGc() !== sentinel) throw Error('cached value lost after GC');",
                );
                let stats = cx.vm().jit_stats();
                assert!(stats.native_instructions > 0, "tier {tier:?}: {stats:?}");
                let backoff = cx.vm().jit_backoff_stats();
                assert!(backoff.native_get_named_property_hits > 0, "{backoff:?}");
                assert!(backoff.native_get_named_property_misses > 0, "{backoff:?}");
            },
        );
    }
}

#[test]
fn own_null_compare_checks_both_orientations_and_preserves_coercion() {
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::OwnNull)),
        |mut cx| {
            eval_checked(
                cx,
                r#"
                function compare(a, b) {
                    let result;
                    for (let i = 0; i < 1100; i++) result = a == b;
                    return result;
                }
                function notCompare(a, b) {
                    let result;
                    for (let i = 0; i < 1100; i++) result = a != b;
                    return result;
                }
                const values = [null, undefined, 0, false, {}, 'x'];
                const expected = [
                    [true,  true,  false, false, false, false],
                    [true,  true,  false, false, false, false],
                    [false, false, true,  true,  false, false],
                    [false, false, true,  true,  false, false],
                    [false, false, false, false, true,  false],
                    [false, false, false, false, false, true ],
                ];
                for (let i = 0; i < values.length; i++) {
                    for (let j = 0; j < values.length; j++) {
                        const a = values[i], b = values[j];
                        if (compare(a, b) !== expected[i][j] ||
                            notCompare(a, b) !== !expected[i][j])
                            throw Error('loose equality matrix');
                        if (compare(b, a) !== expected[j][i] ||
                            notCompare(b, a) !== !expected[j][i])
                            throw Error('reversed loose equality matrix');
                    }
                }
                let conversions = 0;
                const coercible = { [Symbol.toPrimitive]() { conversions++; return 0; } };
                if (compare(coercible, 1) !== false) throw Error('ordinary coercion result');
                if (conversions !== 1100) throw Error('coercion side effect count: ' + conversions);
                "#,
            );
            let stats = cx.vm().jit_stats();
            let backoff = cx.vm().jit_backoff_stats();
            assert!(stats.native_instructions > 0, "{stats:?}");
            assert!(backoff.native_null_compare_hits > 0, "{backoff:?}");
            assert!(backoff.native_null_compare_misses > 0, "{backoff:?}");
        },
    );
}

#[test]
fn packet_add_to_backedge_requires_null_compare_tier() {
    let script = r#"
        function addTo(head, tail) {
            let node = head;
            while (node.link != null) node = node.link;
            node.link = tail;
        }
        const head = { link: null };
        for (let i = 0; i < 700; i++) {
            const tail = { link: null };
            addTo(head, tail);
        }
        let count = 0;
        for (let node = head; node != null; node = node.link) count++;
        if (count !== 701) throw Error('linked-list traversal lost a node');
    "#;
    let mut instruction_counts = Vec::new();
    for tier in [None, Some(JitReadTier::Own), Some(JitReadTier::OwnNull)] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_read_tier(tier),
            |mut cx| {
                eval_checked(cx, script);
                let jit = cx.vm().jit_stats();
                instruction_counts.push(jit.native_instructions);
                assert!(jit.native_entries > 0, "tier {tier:?}: {jit:?}");
                if tier == Some(JitReadTier::OwnNull) {
                    let backoff = cx.vm().jit_backoff_stats();
                    assert!(backoff.native_null_compare_hits > 0, "{backoff:?}");
                    let exits = cx.vm().jit_exit_profiles();
                    assert!(exits.iter().any(|row| row.native_backedges > 0), "{exits:?}");
                }
                if tier == Some(JitReadTier::Own) {
                    let exits = cx.vm().jit_exit_profiles();
                    assert!(exits.iter().all(|row| row.native_backedges == 0), "{exits:?}");
                }
            },
        );
    }
    assert!(instruction_counts[2] > instruction_counts[1], "{instruction_counts:?}");
}

#[test]
fn array_read_tiers_preserve_mutation_holes_and_fallback_effects() {
    for tier in [JitReadTier::ArrayLength, JitReadTier::DenseIndex] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_read_tier(Some(tier)),
            |mut cx| {
                eval_checked(
                    cx,
                    r#"
                    function readLength(a, n) {
                        let result;
                        for (let i = 0; i < n; i++) result = a.length;
                        return result;
                    }
                    function readIndex(a, n) {
                        let sum = 0;
                        for (let round = 0; round < n; round++)
                            for (let i = 0; i < a.length; i++) sum += a[i];
                        return sum;
                    }
                    function readRepeated(a, key, n) {
                        let result;
                        for (let i = 0; i < n; i++) result = a[key];
                        return result;
                    }
                    const values = [2, 3, 5, 7];
                    if (readLength(values, 1200) !== 4) throw Error('initial length');
                    values.length = 2;
                    if (readLength(values, 1200) !== 2) throw Error('shortened length');
                    const alias = values;
                    alias.push(11, 13);
                    if (values.length !== 4) throw Error('array alias mutation');
                    if (readLength(values, 1200) !== 4) throw Error('grown length');
                    if (readIndex(values, 1200) !== 29 * 1200) throw Error('dense sum');
                    if (readRepeated(values, '0', 1100) !== 2)
                        throw Error('string index key fallback');
                    if (readRepeated(values, 4, 1100) !== undefined)
                        throw Error('out-of-range index fallback');
                    const sparse = [];
                    sparse[1000000] = 23;
                    if (readRepeated(sparse, 1000000, 1100) !== 23)
                        throw Error('sparse large index fallback');

                    let holeGetterCalls = 0;
                    Object.defineProperty(Array.prototype, '2', {
                        configurable: true,
                        get() { holeGetterCalls++; return 17; }
                    });
                    try {
                        const withHole = [1, 2, , 4];
                        if (readRepeated(withHole, 2, 1100) !== 17 || holeGetterCalls !== 1100)
                            throw Error('inherited hole getter');
                    } finally { delete Array.prototype[2]; }

                    let getterCalls = 0;
                    const changing = [1, 2, 3, 4];
                    Object.defineProperty(changing, '1', { configurable: true, get() {
                        getterCalls++;
                        changing.length = 1;
                        return 9;
                    }});
                    // The first read truncates the later slots. The current getter
                    // still completes once, and the next iteration sees index 0.
                    if (readRepeated(changing, 1, 1100) !== undefined || getterCalls !== 1)
                        throw Error('mutating getter replay or skipped');

                    let lengthReads = 0;
                    const arrayLike = { get length() { lengthReads++; return 3; } };
                    if (readLength(arrayLike, 1100) !== 3 || lengthReads !== 1100)
                        throw Error('length fallback replay or skipped');
                    let indexReads = 0;
                    const proxy = new Proxy([8, 9], { get(target, key, receiver) {
                        if (key === '0') indexReads++;
                        return Reflect.get(target, key, receiver);
                    }});
                    if (readRepeated(proxy, 0, 1100) !== 8 || indexReads !== 1100)
                        throw Error('proxy index fallback replay or skipped');
                    let throwingCalls = 0;
                    const throwing = [];
                    Object.defineProperty(throwing, '0', { get() {
                        throwingCalls++;
                        throw 31;
                    }});
                    for (let i = 0; i < 1100; i++) {
                        try {
                            readRepeated(throwing, 0, 2);
                            throw Error('missing indexed getter throw');
                        } catch (error) {
                            if (error !== 31) throw error;
                        }
                    }
                    if (throwingCalls !== 1100)
                        throw Error('throwing getter replayed or skipped: ' + throwingCalls);
                "#,
                );
                let stats = cx.vm().jit_stats();
                let backoff = cx.vm().jit_backoff_stats();
                assert!(stats.native_instructions > 0, "tier {tier:?}: {stats:?}");
                match tier {
                    JitReadTier::ArrayLength => {
                        assert!(backoff.native_array_length_hits > 0, "{backoff:?}")
                    }
                    JitReadTier::DenseIndex => {
                        assert!(backoff.native_dense_index_hits > 0, "{backoff:?}");
                        assert!(backoff.native_dense_index_misses > 0, "{backoff:?}");
                    }
                    _ => unreachable!(),
                }
            },
        );
    }
}

#[test]
fn dense_array_sum_is_a_positive_control_for_native_backedges() {
    let script = r#"
        function sum(a) {
            let total = 0;
            for (let i = 0; i < a.length; i++) total += a[i];
            return total;
        }
        const data = new Array(4096).fill(1);
        if (sum(data) !== 4096) throw Error('dense sum result');
    "#;
    let mut results = Vec::new();
    for tier in [
        JitReadTier::Own,
        JitReadTier::ArrayLength,
        JitReadTier::DenseIndex,
    ] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_read_tier(Some(tier)),
            |mut cx| {
                eval_checked(cx, script);
                let stats = cx.vm().jit_stats();
                let exits = cx.vm().jit_exit_profiles().to_vec();
                assert!(stats.native_entries > 0, "{tier:?}: {stats:?}");
                let fast = cx.vm().jit_backoff_stats();
                if tier == JitReadTier::ArrayLength {
                    assert!(fast.native_array_length_hits > 0, "{fast:?}");
                } else if tier == JitReadTier::DenseIndex {
                    assert!(fast.native_dense_index_hits > 0, "{fast:?}");
                }
                let scan = exits
                    .iter()
                    .find(|row| row.native_backedges > 0)
                    .or_else(|| exits.iter().find(|row| row.opcode.starts_with("Get")))
                    .expect("scan loop profile missing");
                let backedges = exits
                    .iter()
                    .filter(|row| row.entry_pc == scan.entry_pc)
                    .map(|row| row.native_backedges)
                    .sum::<u64>();
                if tier == JitReadTier::DenseIndex {
                    assert!(backedges > 0, "{tier:?}: no native backward branch: {exits:?}");
                } else {
                    assert_eq!(
                        backedges, 0,
                        "{tier:?}: unexpected native backward branch: {exits:?}"
                    );
                }
                results.push((
                    tier,
                    scan.entry_pc,
                    scan.opcode.clone(),
                    stats.native_entries,
                    stats.native_instructions,
                    backedges,
                    fast.native_array_length_hits,
                    fast.native_dense_index_hits,
                ));
            },
        );
    }
    assert!(
        results.windows(2).all(|pair| pair[0].1 == pair[1].1),
        "control entry PC changed between tiers: {results:?}"
    );
    eprintln!("dense array positive control: {results:?}");
}

#[test]
fn dense_mul_and_log_not_tiers_preserve_semantics_and_make_progress() {
    // Keep each candidate in its own loop so that the profile's backward
    // branch proves that the newly admitted opcode ran natively.  The other
    // tiers are controls for admission at the same source loop.
    let mul_script = r#"
        function multiply(a, b) {
            let result = 1;
            for (let i = 0; i < 2048; i++) result = a * b;
            return result;
        }
        if (multiply(-3, 7) !== -21) throw Error('multiply result');
    "#;
    let not_script = r#"
        function negateTruth(value) {
            let result;
            for (let i = 0; i < 2048; i++) result = !value;
            return result;
        }
        if (negateTruth('') !== true || negateTruth('x') !== false)
            throw Error('logical not result');
    "#;
    let tiers = [
        JitReadTier::DenseIndex,
        JitReadTier::DenseMul,
        JitReadTier::DenseMulNot,
    ];
    let mut mul_rows = Vec::new();
    let mut not_rows = Vec::new();
    for tier in tiers {
        for (script, opcode, rows) in [
            (mul_script, "Mul", &mut mul_rows),
            (not_script, "LogNot", &mut not_rows),
        ] {
            with_test_context(
                OptionsBuilder::new()
                    .jit(true)
                    .jit_stats(true)
                    .jit_read_tier(Some(tier)),
                |mut cx| {
                    eval_checked(cx, script);
                    let stats = cx.vm().jit_stats();
                    let exits = cx.vm().jit_exit_profiles().to_vec();
                    assert!(stats.native_entries > 0, "{tier:?}: {stats:?}");
                    let row = exits
                        .iter()
                        .find(|r| r.opcode == opcode)
                        // A supported opcode completes and has no exit row;
                        // in that case the isolated function's first profile
                        // still identifies its only native entry.
                        .or_else(|| exits.first())
                        .unwrap_or_else(|| {
                            panic!("{tier:?}: no loop profile for {opcode}: {exits:?}")
                        });
                    let entry_pc = row.entry_pc;
                    let backedges = exits
                        .iter()
                        .filter(|r| r.entry_pc == entry_pc)
                        .map(|r| r.native_backedges)
                        .sum::<u64>();
                    if tier == JitReadTier::DenseIndex {
                        assert_eq!(
                            backedges, 0,
                            "baseline unexpectedly admitted {opcode}: {exits:?}"
                        );
                    } else if (opcode == "Mul"
                        && matches!(tier, JitReadTier::DenseMul | JitReadTier::DenseMulNot))
                        || (opcode == "LogNot" && tier == JitReadTier::DenseMulNot)
                    {
                        assert!(
                            backedges > 0,
                            "{tier:?} did not make native progress for {opcode}: {exits:?}"
                        );
                    } else {
                        assert_eq!(backedges, 0, "{tier:?} admitted gated {opcode}: {exits:?}");
                    }
                    rows.push((
                        tier,
                        entry_pc,
                        stats.native_entries,
                        stats.native_instructions,
                        backedges,
                    ));
                },
            );
        }
    }
    assert!(
        mul_rows.windows(2).all(|p| p[0].1 == p[1].1),
        "mul loop entry changed: {mul_rows:?}"
    );
    assert!(
        not_rows.windows(2).all(|p| p[0].1 == p[1].1),
        "not loop entry changed: {not_rows:?}"
    );
    eprintln!("dense mul controls: mul={mul_rows:?}, lognot={not_rows:?}");
}

#[test]
fn dense_mul_and_log_not_semantics_match_vm_fallbacks() {
    for tier in [
        JitReadTier::DenseIndex,
        JitReadTier::DenseMul,
        JitReadTier::DenseMulNot,
    ] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_read_tier(Some(tier)),
            |cx| {
                eval_checked(
                    cx,
                    r#"
                function mul(a, b) { let r; for (let i = 0; i < 1100; i++) r = a * b; return r; }
                if (mul(-0, 3) !== 0 || !Object.is(mul(-0, 3), -0)) throw Error('negative zero');
                if (mul(-0, -3) !== 0 || !Object.is(mul(-0, -3), 0)) throw Error('positive zero');
                if (!Object.is(mul(0, -3), -0) || !Object.is(mul(-3, 0), -0))
                    throw Error('Smi negative zero');
                if (mul(-2147483648, 1) !== -2147483648) throw Error('signed 32-bit boundary');
                if (mul(-2147483648, -1) !== 2147483648) throw Error('signed 32-bit overflow');
                if (mul(1073741824, 4) !== 4294967296) throw Error('32-bit overflow');
                if (mul(3n, 7n) !== 21n) throw Error('bigint multiplication');
                let conversions = 0;
                const coercible = { [Symbol.toPrimitive]() { conversions++; return 6; } };
                if (mul(coercible, 7) !== 42 || conversions !== 1100) throw Error('coercion count');
                let throws = 0;
                const throwing = { [Symbol.toPrimitive]() { throws++; throw 37; } };
                try { mul(throwing, 2); throw Error('missing coercion throw'); }
                catch (e) { if (e !== 37) throw e; }
                if (throws !== 1) throw Error('throwing coercion replay');
                try { mul(1n, 1); throw Error('missing mixed bigint throw'); }
                catch (e) { if (!(e instanceof TypeError)) throw e; }

                function not(v) { let r; for (let i = 0; i < 1100; i++) r = !v; return r; }
                const truthCases = [
                    [undefined, true], [null, true], [false, true], [true, false],
                    [0, true], [-0, true], [NaN, true], [1, false],
                    ['', true], ['x', false], [0n, true], [1n, false],
                    [{}, false], [[], false]
                ];
                for (const [value, expected] of truthCases)
                    if (not(value) !== expected) throw Error('truthiness case');
                let conversionsNot = 0;
                const object = { [Symbol.toPrimitive]() { conversionsNot++; throw 41; } };
                if (not(object) !== false || conversionsNot !== 0) throw Error('object conversion on ToBoolean');
            "#,
                )
            },
        );
    }
}

#[test]
fn string_own_read_tiers_guard_keys_receivers_and_effectful_fallbacks() {
    let script = r#"
        function read(target, key, n) {
            let result;
            for (let i = 0; i < n; i++) result = target[key];
            return result;
        }
        const first = { value: 17 };
        const second = { padding: 1, value: 29 };
        const equalKey = ('_value_').slice(1, 6);
        if (read(first, 'value', 1200) !== 17) throw Error('first own data');
        if (read(second, equalKey, 1200) !== 29) throw Error('equal separately made key');
        if (read(first, 'value', 1200) !== 17) throw Error('key/receiver switch');

        // Index strings and ordinary property names use different key forms.
        const numericNames = {
            '0': 101, '01': 103, '-0': 107,
            '4294967294': 109, '4294967295': 113
        };
        for (const [key, expected] of [
            ['0', 101], ['01', 103], ['-0', 107],
            ['4294967294', 109], ['4294967295', 113]
        ]) {
            if (read(numericNames, key, 1100) !== expected)
                throw Error('numeric-looking string key ' + key);
        }

        // Mutating the receiver's shape after the site is hot must not leave a
        // stale slot pointer or return a value from its previous shape.
        first.extra = 31;
        if (read(first, 'value', 1200) !== 17) throw Error('shape mutation');
        delete first.value;
        if (read(first, 'value', 1200) !== undefined) throw Error('deleted own property');

        const parent = { inherited: 43 };
        const child = Object.create(parent);
        if (read(child, 'inherited', 1200) !== 43) throw Error('inherited property');
        if (read(child, 'absent', 1200) !== undefined) throw Error('missing property');

        let getterCalls = 0;
        const accessor = { get value() { getterCalls++; return 53; } };
        if (read(accessor, 'value', 1200) !== 53 || getterCalls !== 1200)
            throw Error('getter replay or skipped');
        let proxyCalls = 0;
        const proxy = new Proxy(first, { get(target, key, receiver) {
            if (key === 'value') proxyCalls++;
            return Reflect.get(target, key, receiver);
        }});
        if (read(proxy, 'value', 1200) !== undefined || proxyCalls !== 1200)
            throw Error('proxy get replay or skipped');

        let conversions = 0;
        const coercibleKey = { [Symbol.toPrimitive]() { conversions++; return 'value'; } };
        if (read(second, coercibleKey, 1200) !== 29 || conversions !== 1200)
            throw Error('key coercion count');
        let throws = 0;
        const throwingKey = { [Symbol.toPrimitive]() { throws++; throw 61; } };
        try { read(second, throwingKey, 2); throw Error('missing key coercion throw'); }
        catch (e) { if (e !== 61) throw e; }
        if (throws !== 1) throw Error('throwing key coercion replay');
    "#;

    let mut rows = Vec::new();
    for tier in [
        JitReadTier::DenseMulNot,
        JitReadTier::StringOwn,
        JitReadTier::StringOwnMulImm,
    ] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_read_tier(Some(tier)),
            |mut cx| {
                eval_checked(cx, script);
                let stats = cx.vm().jit_stats();
                let exits = cx.vm().jit_exit_profiles().to_vec();
                let backoff = cx.vm().jit_backoff_stats();
                assert!(stats.native_entries > 0, "{tier:?}: {stats:?}");
                assert!(stats.native_instructions > 0, "{tier:?}: {stats:?}");
                let read_row = exits
                    .iter()
                    .find(|row| row.opcode == "GetProperty")
                    .or_else(|| exits.first())
                    .unwrap_or_else(|| panic!("missing read-site profile: {exits:?}"));
                let read_entry = read_row.entry_pc;
                let code_id = read_row.code_id;
                let backedges = exits
                    .iter()
                    .filter(|row| row.code_id == code_id && row.entry_pc == read_entry)
                    .map(|row| row.native_backedges_to_entry)
                    .sum::<u64>();
                if tier == JitReadTier::DenseMulNot {
                    assert_eq!(backedges, 0, "tier unexpectedly admitted read: {exits:?}");
                } else {
                    assert!(backedges > 0, "{tier:?} made no native loop progress: {exits:?}");
                    assert!(backoff.native_string_own_hits > 0, "{tier:?}: {backoff:?}");
                    assert!(backoff.native_string_own_misses > 0, "{tier:?}: {backoff:?}");
                }
                rows.push((
                    tier,
                    code_id,
                    read_entry,
                    stats.native_entries,
                    stats.native_instructions,
                    backedges,
                ));

                // Exercise cache invalidation after references used by the loop
                // have survived collection.
                Heap::run_gc(cx, GcType::Normal);
                eval_checked(
                    cx,
                    "if (read(second, 'value', 1200) !== 29) throw Error('post-GC read');",
                );
            },
        );
    }
    assert!(
        rows.windows(2)
            .all(|pair| pair[0].1 == pair[1].1 && pair[0].2 == pair[1].2),
        "read entry moved: {rows:?}"
    );
    eprintln!("string-own tier controls: {rows:?}");
}

#[test]
fn string_own_mul_imm_tier_preserves_literal_multiply_edges() {
    let script = r#"
        function multiply(a, n) {
            let result;
            for (let i = 0; i < n; i++) result = a * 3;
            return result;
        }
        function multiplyNegative(a, n) {
            let result;
            for (let i = 0; i < n; i++) result = a * -3;
            return result;
        }
        if (multiply(-7, 1200) !== -21) throw Error('literal multiply');
        if (!Object.is(multiply(-0, 1200), -0)) throw Error('negative zero');
        if (multiply(-2147483648, 1200) !== -6442450944) throw Error('signed overflow');
        if (multiplyNegative(7, 1200) !== -21 || !Object.is(multiplyNegative(0, 1200), -0))
            throw Error('negative immediate or Smi negative zero');
        let conversions = 0;
        const coercible = { [Symbol.toPrimitive]() { conversions++; return 5; } };
        if (multiply(coercible, 1200) !== 15 || conversions !== 1200)
            throw Error('literal multiply coercion');
        let throws = 0;
        const throwing = { [Symbol.toPrimitive]() { throws++; throw 67; } };
        try { multiply(throwing, 2); throw Error('missing multiply throw'); }
        catch (e) { if (e !== 67) throw e; }
        if (throws !== 1) throw Error('multiply throw replay');
    "#;
    for tier in [JitReadTier::DenseMulNot, JitReadTier::StringOwnMulImm] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_read_tier(Some(tier)),
            |mut cx| {
                eval_checked(cx, script);
                let stats = cx.vm().jit_stats();
                let exits = cx.vm().jit_exit_profiles().to_vec();
                assert!(stats.native_instructions > 0, "{tier:?}: {stats:?}");
                assert!(
                    exits.iter().any(|row| row.opcode == "MulImm"),
                    "fixture did not execute the MulImm bytecode path: {exits:?}"
                );
                let row = exits
                    .iter()
                    .find(|row| row.opcode == "MulImm")
                    .unwrap_or_else(|| panic!("no multiply loop profile: {exits:?}"));
                let backedges = exits
                    .iter()
                    .filter(|profile| {
                        profile.code_id == row.code_id && profile.entry_pc == row.entry_pc
                    })
                    .map(|profile| profile.native_backedges_to_entry)
                    .sum::<u64>();
                if tier == JitReadTier::DenseMulNot {
                    assert_eq!(backedges, 0, "baseline admitted literal multiply: {exits:?}");
                } else {
                    assert!(backedges > 0, "literal multiply made no native progress: {exits:?}");
                }
            },
        );
    }
}

#[test]
fn method_call_tier_resumes_once_and_rechecks_prototype_methods() {
    // Keep the call site hot long enough to enter native code. The post-call
    // increment and return value make a successful native continuation visible.
    let script = r#"
        const proto = { run() { if (this !== receiver) throw Error('wrong this'); this.calls++; } };
        const middle = Object.create(proto);
        const receiver = Object.create(middle);
        receiver.calls = 0;
        function drive(target, n) {
            let i = 0;
            while (i < n) { target.run(); i++; }
            return i;
        }
        if (drive(receiver, 3000) !== 3000 || receiver.calls !== 3000)
            throw Error('normal method call or continuation');
        // Cached prototype slot must be reread after replacement, and receiver
        // shadowing must take precedence over the prototype method.
        let replacementCalls = 0;
        proto.run = function() { if (this !== receiver) throw Error('replacement this'); replacementCalls++; };
        if (drive(receiver, 100) !== 100 || replacementCalls !== 100)
            throw Error('prototype replacement');
        let middleCalls = 0;
        middle.run = function() { if (this !== receiver) throw Error('middle this'); middleCalls++; };
        if (drive(receiver, 100) !== 100 || middleCalls !== 100)
            throw Error('intermediate prototype shadow');
        let ownCalls = 0;
        receiver.run = function() { if (this !== receiver) throw Error('shadow this'); ownCalls++; };
        if (drive(receiver, 100) !== 100 || ownCalls !== 100)
            throw Error('receiver shadowing');
    "#;
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::MethodCall)),
        |mut cx| {
            eval_checked(cx, script);
            let stats = cx.vm().jit_stats();
            let backoff = cx.vm().jit_backoff_stats();
            assert!(stats.native_instructions > 0, "{stats:?}");
            assert!(backoff.method_call_completions > 0, "{backoff:?}");
            assert!(
                backoff.method_call_resumes > 0,
                "normal call never resumed native code: {backoff:?}"
            );
            Heap::run_gc(cx, GcType::Normal);
            eval_checked(
                cx,
                "if (drive(receiver, 25) !== 25 || ownCalls !== 125) throw Error('post-GC method');",
            );
        },
    );
}

#[test]
fn method_proto_tier_stops_before_call_and_method_call_resumes_same_site() {
    let script = r#"
        const proto = { run() { if (this !== receiver) throw Error('wrong this'); this.calls++; } };
        const middle = Object.create(proto);
        const receiver = Object.create(middle);
        receiver.calls = 0;
        function drive(target, n) {
            let i = 0;
            while (i < n) { target.run(); i++; }
            return i;
        }
        if (drive(receiver, 3000) !== 3000 || receiver.calls !== 3000)
            throw Error('initial inherited call');
        let replacementCalls = 0;
        proto.run = function() { if (this !== receiver) throw Error('replacement this'); replacementCalls++; };
        if (drive(receiver, 100) !== 100 || replacementCalls !== 100)
            throw Error('prototype replacement');
        let middleCalls = 0;
        middle.run = function() { if (this !== receiver) throw Error('middle this'); middleCalls++; };
        if (drive(receiver, 100) !== 100 || middleCalls !== 100)
            throw Error('intermediate prototype shadow');
        let ownCalls = 0;
        receiver.run = function() { if (this !== receiver) throw Error('shadow this'); ownCalls++; };
        if (drive(receiver, 100) !== 100 || ownCalls !== 100)
            throw Error('receiver shadowing');
    "#;

    let mut proto_exit_pc = None;
    for tier in [JitReadTier::MethodProto, JitReadTier::MethodCall] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_read_tier(Some(tier)),
            |mut cx| {
                eval_checked(cx, script);
                let stats = cx.vm().jit_stats();
                let backoff = cx.vm().jit_backoff_stats();
                let exits = cx.vm().jit_exit_profiles();
                assert!(stats.native_instructions > 0, "{tier:?}: {stats:?}");
                if tier == JitReadTier::MethodProto {
                    let call_exit = exits
                        .iter()
                        .find(|row| row.opcode == "CallWithReceiver" && row.reason == 3)
                        .unwrap_or_else(|| panic!("missing unexecuted call exit: {exits:?}"));
                    assert_eq!(call_exit.exit_pc, call_exit.instruction_pc, "{call_exit:?}");
                    proto_exit_pc = Some(call_exit.instruction_pc as u32);
                    assert_eq!(
                        backoff.method_call_completions, 0,
                        "prototype-only tier executed calls: {backoff:?}"
                    );
                    assert_eq!(
                        backoff.method_call_unexecuted, 0,
                        "prototype-only tier entered call helper: {backoff:?}"
                    );
                } else {
                    assert!(backoff.method_call_completions > 0, "{backoff:?}");
                    assert!(backoff.method_call_resumes > 0, "{backoff:?}");
                    let site_profiles = cx.vm().jit_method_call_profiles();
                    assert_eq!(backoff.method_call_profiles_dropped, 0, "{backoff:?}");
                    assert!(
                        site_profiles
                            .iter()
                            .any(|row| { Some(row.instruction_pc) == proto_exit_pc }),
                        "call completion was not attributed to the MethodProto exit site: {site_profiles:?}; {proto_exit_pc:?}"
                    );
                    let attributed_completions =
                        site_profiles.iter().map(|row| row.completions).sum::<u64>();
                    assert_eq!(
                        attributed_completions, backoff.method_call_completions,
                        "{backoff:?}"
                    );
                    assert!(
                        proto_exit_pc.is_some(),
                        "MethodProto did not record its unexecuted call site"
                    );
                }
            },
        );
    }

    let start = script.find("function drive(target, n)").unwrap();
    let pc = proto_exit_pc.unwrap() as usize;
    for (site, should_complete) in [
        ((start, pc), true),
        ((start, pc + 1), false),
        ((start + 1, pc), false),
    ] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_read_tier(Some(JitReadTier::MethodCall))
                .jit_method_call_site(Some(site)),
            |mut cx| {
                eval_checked(cx, script);
                let stats = cx.vm().jit_backoff_stats();
                assert_eq!(
                    stats.method_call_completions > 0,
                    should_complete,
                    "{site:?}: {stats:?}"
                );
            },
        );
    }
}

#[test]
fn method_smi_tiers_preserve_bitwise_and_comparison_fallbacks() {
    let script = r#"
        function bitAnd(a, b, n) {
            let result = a;
            for (let i = 0; i < n; i++) result = result & b;
            return result;
        }
        function bitAndEach(value, other, n) {
            let result;
            for (let i = 0; i < n; i++) result = value & other;
            return result;
        }
        function looseEqual(a, b, n) {
            let result;
            for (let i = 0; i < n; i++) result = a == b;
            return result;
        }
        function looseEqualEach(value, n) {
            let result;
            for (let i = 0; i < n; i++) result = value == 9;
            return result;
        }
        function looseNotEqual(a, b, n) {
            let result;
            for (let i = 0; i < n; i++) result = a != b;
            return result;
        }

        // Signed i32 endpoints and same-register input/output exercise raw Smi
        // representation without assuming that JS literals share Rust's type.
        if (bitAnd(-2147483648, -1, 1200) !== -2147483648) throw Error('signed min');
        if (bitAnd(2147483647, -1, 1200) !== 2147483647) throw Error('signed max');
        if (bitAnd(-1, 0x55555555, 1200) !== 0x55555555) throw Error('signed mask');
        if (!looseEqual(-2147483648, -2147483648, 1200)) throw Error('smi equal');
        if (!looseNotEqual(2147483647, -2147483648, 1200)) throw Error('smi not equal');

        // The guarded tier must leave non-Smi coercions and their exceptions to
        // the VM, exactly once per source operation.
        let conversions = 0;
        const coercible = { [Symbol.toPrimitive]() { conversions++; return 7; } };
        const coercibleResult = bitAndEach(coercible, 3, 120);
        if (coercibleResult !== 3 || conversions !== 120)
            throw Error('bitwise conversion count: ' + coercibleResult + '/' + conversions);
        let throws = 0;
        const throwing = { [Symbol.toPrimitive]() { throws++; if (throws === 120) throw 67; return 7; } };
        try { bitAndEach(throwing, 3, 120); throw Error('missing bitwise throw'); }
        catch (e) { if (e !== 67) throw e; }
        if (throws !== 120) throw Error('bitwise throw replay');

        // Nullish loose equality retains its special rule; other primitive
        // combinations, including BigInt/Number, use normal loose equality.
        if (!looseEqual(null, undefined, 1200) || looseEqual(null, 0, 1200))
            throw Error('nullish loose equality');
        if (!looseEqual(1n, 1, 1200) || !looseNotEqual(1n, 2, 1200))
            throw Error('BigInt/Number loose equality');
        let compareConversions = 0;
        const compareCoercible = { [Symbol.toPrimitive]() { compareConversions++; return 9; } };
        if (!looseEqualEach(compareCoercible, 120) || compareConversions !== 120)
            throw Error('comparison conversion count');
        let compareThrows = 0;
        const compareThrowing = { [Symbol.toPrimitive]() { compareThrows++; if (compareThrows === 120) throw 68; return 9; } };
        try { looseEqualEach(compareThrowing, 120); throw Error('missing comparison throw'); }
        catch (e) { if (e !== 68) throw e; }
        if (compareThrows !== 120) throw Error('comparison throw replay');

        if (bitAnd(1n, 3n, 1) !== 1n) throw Error('BigInt bitwise fallback');
        let bigintBitwiseThrows = 0;
        try { bitAnd(1n, 3, 1); throw Error('missing mixed bitwise throw'); }
        catch (e) { if (!(e instanceof TypeError)) throw e; bigintBitwiseThrows++; }
        if (bigintBitwiseThrows !== 1) throw Error('mixed BigInt bitwise throw');
    "#;

    for tier in [JitReadTier::MethodBitAnd, JitReadTier::MethodSmiCompare] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_read_tier(Some(tier)),
            |mut cx| {
                eval_checked(cx, script);
                let stats = cx.vm().jit_stats();
                let backoff = cx.vm().jit_backoff_stats();
                let exits = cx.vm().jit_exit_profiles();
                assert!(stats.native_entries > 0, "{tier:?}: {stats:?}");
                assert!(
                    backoff.native_backedges > 0,
                    "{tier:?}: no native loop progress: {backoff:?}"
                );
                for opcode in ["BitAnd", "LooseEqual"] {
                    assert!(
                        exits
                            .iter()
                            .any(|row| row.opcode == opcode && row.reason == 1),
                        "{tier:?}: {opcode} did not take its pre-operation Smi guard: {exits:?}"
                    );
                }
            },
        );
    }
}

#[test]
fn method_smi_compare_tier_admits_only_its_comparison_loop() {
    let script = r#"
        function looseEqual(a, b, n) {
            let result;
            for (let i = 0; i < n; i++) result = a == b;
            return result;
        }
        if (!looseEqual(11, 11, 1200)) throw Error('comparison result');
    "#;
    let mut backedges_by_tier = Vec::new();
    for tier in [JitReadTier::MethodBitAnd, JitReadTier::MethodSmiCompare] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_read_tier(Some(tier)),
            |mut cx| {
                eval_checked(cx, script);
                let backoff = cx.vm().jit_backoff_stats();
                if tier == JitReadTier::MethodBitAnd {
                    assert_eq!(
                        backoff.native_backedges, 0,
                        "comparison escaped its tier gate: {backoff:?}"
                    );
                } else {
                    assert!(
                        backoff.native_backedges > 0,
                        "Smi comparison made no native progress: {backoff:?}"
                    );
                }
                backedges_by_tier.push((tier, backoff.native_backedges));
            },
        );
    }
    assert_eq!(backedges_by_tier.len(), 2, "{backedges_by_tier:?}");
}

#[test]
fn method_call_fallback_runs_getters_throws_and_reentrant_effects_once() {
    let script = r#"
        let getterCalls = 0, methodCalls = 0, callbackCalls = 0, reentries = 0;
        const getterReceiver = { get run() { getterCalls++; return function() { methodCalls++; }; } };
        function driveGetter(target, n) { let i = 0; while (i < n) { target.run(); i++; } return i; }
        if (driveGetter(getterReceiver, 300) !== 300 || getterCalls !== 300 || methodCalls !== 300)
            throw Error('getter fallback replay');
        const thrownObject = { marker: 73 };
        let throwCalls = 0;
        const throwing = Object.create({ run() { throwCalls++; if (throwCalls === 300) throw thrownObject; } });
        function driveThrow(target, n) { let i = 0; while (i < n) { target.run(); i++; } return i; }
        try { driveThrow(throwing, 400); throw Error('missing method throw'); }
        catch (e) { if (e !== thrownObject || e.marker !== 73) throw e; }
        if (throwCalls !== 300) throw Error('throwing callee replay');
        const catchesInside = { run() { try { throw 91; } catch (e) { if (e !== 91) throw e; methodCalls++; } } };
        function driveCaught(target, n) { let i = 0; while (i < n) { target.run(); i++; } return i; }
        if (driveCaught(catchesInside, 300) !== 300 || methodCalls !== 600)
            throw Error('callee-caught throw replay');
        if (methodCalls !== 600) throw Error('caller-caught throwing callee replay');
        const reentrant = Object.create({ run() { reentries++; callback(); } });
        function callback() { callbackCalls++; }
        function driveReentrant(target, n) { let i = 0; while (i < n) { target.run(); i++; } return i; }
        if (driveReentrant(reentrant, 300) !== 300 || reentries !== 300 || callbackCalls !== 300)
            throw Error('reentrant effects repeated');
    "#;
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::MethodCall)),
        |mut cx| {
            eval_checked(cx, script);
            let stats = cx.vm().jit_stats();
            let backoff = cx.vm().jit_backoff_stats();
            assert!(stats.native_instructions > 0, "{stats:?}");
            assert!(backoff.method_call_throws > 0, "throw path missing: {backoff:?}");
            assert_eq!(
                backoff.method_call_resumes
                    + backoff.method_call_resume_invalidations
                    + backoff.method_call_resume_budget_exits,
                backoff.method_call_completions,
                "every completed method call must be classified exactly once: {backoff:?}"
            );
        },
    );
}

#[test]
fn recursive_method_calls_fall_back_without_accumulating_native_dispatch_frames() {
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::MethodCall)),
        |mut cx| {
            eval_checked(
                cx,
                r#"
                let calls = 0;
                let depth = 128;
                const recursive = { run() {
                    calls++;
                    if (--depth > 0) this.run();
                } };
                function drive(target, n) {
                    let i = 0;
                    while (i < n) { target.run(); i++; }
                    return i;
                }
                if (drive(recursive, 128) !== 128 || calls !== 255)
                    throw Error('recursive warmup method count');
                depth = 128;
                const before = calls;
                if (drive(recursive, 1) !== 1 || calls - before !== 128)
                    throw Error('recursive hot call depth or effect count');
                "#,
            );
            let backoff = cx.vm().jit_backoff_stats();
            assert!(backoff.method_call_resumes > 0, "{backoff:?}");
            assert!(backoff.method_call_completions > 0, "{backoff:?}");
        },
    );
}

#[test]
fn nonzero_argument_method_call_is_rejected_before_runtime_helper_activation() {
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::MethodCall)),
        |mut cx| {
            eval_checked(
                cx,
                r#"
                let calls = 0;
                const receiver = Object.create({ run(value) { calls++; return value + 1; } });
                function drive(target, n) {
                    let i = 0, total = 0;
                    while (i < n) { total += target.run(i); i++; }
                    return total;
                }
                if (drive(receiver, 1200) !== 720600 || calls !== 1200)
                    throw Error('nonzero-argument method call fallback');
                "#,
            );
            let stats = cx.vm().jit_stats();
            let backoff = cx.vm().jit_backoff_stats();
            assert!(stats.native_instructions > 0, "{stats:?}");
            assert_eq!(backoff.method_call_completions, 0, "{backoff:?}");
            assert_eq!(
                backoff.method_call_unexecuted, 0,
                "nonzero-argc site entered helper: {backoff:?}"
            );
        },
    );
}

#[test]
fn nested_method_call_helper_is_rejected_while_outer_callee_is_pending() {
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::MethodCall)),
        |mut cx| {
            eval_checked(
                cx,
                r#"
                let innerEffects = 0, outerEffects = 0;
                const innerReceiver = Object.create({ tick() { innerEffects++; } });
                function runInner(target, n) {
                    let i = 0;
                    while (i < n) { target.tick(); i++; }
                    return i;
                }
                const outer = Object.create({ run() {
                    outerEffects++;
                    return runInner(innerReceiver, 10);
                } });
                function driveOuter(target, n) {
                    let i = 0, total = 0;
                    while (i < n) { total += target.run(); i++; }
                    return total;
                }
                if (runInner(innerReceiver, 1000) !== 1000 || innerEffects !== 1000)
                    throw Error('inner warmup');
                "#,
            );
            let before = cx.vm().jit_backoff_stats().method_call_unexecuted;
            eval_checked(
                cx,
                "if (driveOuter(outer, 200) !== 2000 || outerEffects !== 200 || innerEffects !== 3000) throw Error('nested call effects');",
            );
            let stats = cx.vm().jit_stats();
            let backoff = cx.vm().jit_backoff_stats();
            assert!(stats.native_instructions > 0, "{stats:?}");
            assert!(backoff.method_call_resumes > 0, "outer method did not resume: {backoff:?}");
            assert!(
                backoff.method_call_unexecuted > before,
                "nested helper was not rejected before execution: {backoff:?}"
            );
        },
    );
}

#[test]
fn method_call_collection_invalidates_native_resume_after_completed_call() {
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::MethodCall))
            .serialized_heap(None)
            .expose_gc(true),
        |mut cx| {
            eval_checked(
                cx,
                r#"
                let calls = 0;
                const payload = { marker: 481 };
                let receiver;
                const prototype = { run() {
                    if (this !== receiver) throw Error('wrong GC method receiver');
                    calls++;
                    if (calls === 41) gc.run();
                    return payload;
                } };
                receiver = Object.create(prototype);
                function drive(target, n) {
                    let i = 0, value;
                    while (i < n) {
                        value = target.run();
                        i++;
                    }
                    if (value !== payload || value.marker !== 481) throw Error('lost return value');
                    return i;
                }
                if (drive(receiver, 200) !== 200 || calls !== 200)
                    throw Error('method effect count through collection');
                "#,
            );
            let backoff = cx.vm().jit_backoff_stats();
            let profiles = cx.vm().jit_exit_profiles();
            assert!(backoff.method_call_resumes > 0, "{backoff:?}");
            assert_eq!(backoff.method_call_resume_invalidations, 1, "{backoff:?}");
            assert!(
                profiles.iter().any(|row| {
                    row.opcode == "CallWithReceiver"
                        && row.reason == 6
                        && row.exit_pc > row.instruction_pc
                }),
                "call did not complete at its after-PC: {profiles:?}"
            );
        },
    );
}
