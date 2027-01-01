use std::{rc::Rc, sync::Mutex};

#[path = "jit/chain_call.rs"]
mod chain_call;
#[path = "jit/direct_link.rs"]
mod direct_link;
#[path = "jit/execution_control.rs"]
mod execution_control;
#[path = "jit/inline_plan_ops.rs"]
mod inline_plan_ops;
#[path = "jit/string_keys.rs"]
mod string_keys;

use brimstone_core::{
    common::{
        error::FormatOptions,
        options::{JitReadTier, OptionsBuilder},
        wtf_8::Wtf8String,
    },
    parser::source::Source,
    runtime::{
        Context, ContextBuilder,
        bytecode::{instruction::OpCode, jit::JitStats},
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
fn string_index_and_length_keep_utf16_and_survive_collection() {
    let setup = r#"
        function countLines(s, n) {
            let lines = 0;
            for (let i = 0; i < n; i++) {
                if (s[i & 3] === '\n') lines++;
                if (s.length !== 4) throw Error('length');
            }
            return lines;
        }
        function read(s, key) {
            let result;
            for (let i = 0; i < 256; i++) result = s[key];
            return result;
        }
        function checkStrings() {
            if (countLines('a\né\x00', 8000) !== 2000) throw Error('line count');
            if (read('a\né\x00', 2) !== 'é' || read('a\né\x00', 3) !== '\x00')
                throw Error('Latin-1');
            if (read('x\ud83d\ude00', 1) !== '\ud83d' || read('x\ud83d\ude00', 2) !== '\ude00')
                throw Error('UTF-16');
            if (read('a', 0) !== 'a' || read('', 0) !== undefined) throw Error('bounds');
        }
        checkStrings();
    "#;
    run(setup, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, setup);
        let before = cx.vm().jit_backoff_stats();
        assert!(before.native_string_index_hits > 1000, "{before:?}");
        assert!(before.native_string_length_hits > 1000, "{before:?}");
        assert!(before.native_backedges > 0, "{before:?}");
        eval_checked(cx, r#"if (countLines("aaaZ", 8000) !== 0) throw Error("seed");"#);
        Heap::run_gc(cx, GcType::Normal);
        // Recompile with other units so the interpreter cannot refill Z before the probe.
        eval_checked(cx, "checkStrings()");
        let after = cx.vm().jit_backoff_stats();
        assert!(after.native_string_index_hits > before.native_string_index_hits + 1000);
        assert!(after.native_string_length_hits > before.native_string_length_hits + 1000);
        eval_checked(cx, r#"if (countLines("aaaZ", 8000) !== 0) throw Error("probe");"#);
        let probed = cx.vm().jit_backoff_stats();
        assert!(
            probed.native_string_index_uncached_misses > after.native_string_index_uncached_misses
        );
    });
}

#[test]
fn flattened_concat_reuses_string_fast_paths() {
    let script = r#"
        function join(a, b) { return a + b; }
        function scan(s) {
            if (s.charCodeAt(0) !== 65) throw Error('flatten');
            let sum = 0, count = 0;
            for (let i = 0; i < 4000; i++) {
                sum += s.charCodeAt(i & 3);
                if (s[i & 3] === 'A') count++;
            }
            if (sum !== 266000 || count !== 1000) throw Error('concat scan');
        }
        scan(join('AB', 'CD'));
    "#;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, script);
        let stats = cx.vm().jit_backoff_stats();
        assert!(stats.native_char_code_at_hits > 3000, "{stats:?}");
        assert!(stats.native_string_index_hits > 3000, "{stats:?}");
    });
}

#[test]
fn string_index_preserves_prototype_lookups_and_key_coercion() {
    let script = r#"
        let gets = 0, conversions = 0;
        Object.defineProperty(String.prototype, '2', {
            configurable: true, get() { gets++; return 'z'; }
        });
        Object.defineProperty(String.prototype, '-1', {
            configurable: true, get() { gets++; return 'q'; }
        });
        const key = { toString() { conversions++; return '1'; } };
        function verify(s, k, expected) {
            for (let i = 0; i < 512; i++)
                if (s[k] !== expected) throw Error('index ' + k);
        }
        verify('xy', 1, 'y');
        verify('xy', 2, 'z');
        verify('xy', -1, 'q');
        verify('xy', key, 'y');
        verify('abc', 2, 'c');
        if (gets !== 1024 || conversions !== 512) throw Error('replayed side effects');
    "#;
    differential(script);
}

#[test]
fn expanded_jit_load_compare_and_nullish_branch_opcodes_match_interpreter() {
    let script = r#"
        let captured = 13;
        function readScope(n) {
            let total = 0;
            for (let i = 0; i < n; i++) total += captured;
            return total;
        }
        function readConstant(n) {
            let total = 0;
            for (let i = 0; i < n; i++) if ('stable-string' === 'stable-string') total++;
            return total;
        }
        function readGlobal(n) {
            let total = 0;
            for (let i = 0; i < n; i++) if (Math.PI > 3) total++;
            return total;
        }
        let globalGetterCalls = 0;
        Object.defineProperty(globalThis, 'jitGlobalGetterProbe', {
            configurable: true,
            get() { globalGetterCalls++; return 17; }
        });
        function readGlobalGetter(n) {
            let total = 0;
            for (let i = 0; i < n; i++) total += jitGlobalGetterProbe;
            return total;
        }
        function readUnresolved(n) {
            let total = 0;
            for (let i = 0; i < n; i++) if (typeof jitNameThatDoesNotExist === 'undefined') total++;
            return total;
        }
        function strictEqual(a, b, n) {
            let total = 0;
            for (let i = 0; i < n; i++) if (a === b) total++;
            return total;
        }
        function strictNotEqual(a, b, n) {
            let total = 0;
            for (let i = 0; i < n; i++) if (a !== b) total++;
            return total;
        }
        function nullishPick(value, n) {
            let total = 0;
            for (let i = 0; i < n; i++) total += (value ?? 5);
            return total;
        }
        function optionalRead(value, n) {
            let total = 0;
            for (let i = 0; i < n; i++) total += (value?.x ?? 0);
            return total;
        }
        function notNullishPick(value, n) {
            let total = 0;
            for (let i = 0; i < n; i++) total += (value != null ? 1 : 0);
            return total;
        }
        function shortDestructure(holder, n) {
            let total = 0;
            for (let i = 0; i < n; i++) {
                const { value = 23 } = holder;
                total += value;
            }
            return total;
        }
        function longDestructure(holder, k, n) {
            let total = 0;
            for (let i = 0; i < n; i++) {
                const { value = k + k + k + k + k + k + k + k + k + k +
                    k + k + k + k + k + k + k + k + k + k +
                    k + k + k + k + k + k + k + k + k + k +
                    k + k + k + k + k + k + k + k + k + k } = holder;
                total += value;
            }
            return total;
        }
        function longNullishRhs(value, k, n) {
            let total = 0;
            for (let i = 0; i < n; i++) {
                total += value ?? (k + k + k + k + k + k + k + k + k + k +
                    k + k + k + k + k + k + k + k + k + k +
                    k + k + k + k + k + k + k + k + k + k +
                    k + k + k + k + k + k + k + k + k + k);
            }
            return total;
        }
        function longOptionalKey(obj, k, n) {
            let total = 0;
            for (let i = 0; i < n; i++) {
                const value = obj?.[k + k + k + k + k + k + k + k + k + k +
                    k + k + k + k + k + k + k + k + k + k +
                    k + k + k + k + k + k + k + k + k + k +
                    k + k + k + k + k + k + k + k + k + k];
                total += value ?? 0;
            }
            return total;
        }

        if (readScope(1100) !== 14300) throw Error('scope load expected value');
        if (readConstant(1100) !== 1100) throw Error('constant load expected value');
        if (readGlobal(1100) !== 1100) throw Error('global load expected value');
        if (readGlobalGetter(1100) !== 18700 || globalGetterCalls !== 1100)
            throw Error('global getter fallback effects');
        if (readUnresolved(1100) !== 1100) throw Error('unresolved global expected value');
        const object = {};
        if (strictEqual(object, object, 1100) !== 1100) throw Error('strict equal object identity');
        if (strictEqual({}, {}, 1100) !== 0) throw Error('strict equal distinct objects');
        if (strictEqual(7, 7, 1100) !== 1100 || strictEqual(7, 8, 1100) !== 0)
            throw Error('strict equal Smi values');
        if (strictEqual(NaN, NaN, 1100) !== 0 || strictEqual(0, -0, 1100) !== 1100)
            throw Error('strict equal NaN/signed zero');
        function concatenate(left, right) { return left + right; }
        const prefix = 'prefix-'.repeat(16);
        const flatString = 'prefix-'.repeat(17);
        const rope = concatenate(prefix, 'prefix-');
        if (strictEqual(flatString, rope, 1100) !== 1100 ||
            strictEqual(flatString, 'prefix-'.repeat(17), 1100) !== 1100 ||
            strictEqual(rope, rope, 1100) !== 1100 ||
            strictEqual(rope, concatenate(prefix, 'other-'), 1100) !== 0 ||
            strictEqual(BigInt('9007199254740993'), BigInt('9007199254740993'), 1100) !== 1100 ||
            strictEqual(3n, 3, 1100) !== 0) throw Error('strict string or BigInt equality');
        if (strictNotEqual(object, {}, 1100) !== 1100) throw Error('strict not equal object identity');
        if (strictNotEqual(9, 9, 1100) !== 0) throw Error('strict not equal numbers');
        if (strictNotEqual(7, 8, 1100) !== 1100 || strictNotEqual(NaN, NaN, 1100) !== 1100 ||
            strictNotEqual(0, -0, 1100) !== 0) throw Error('strict not equal Smi/NaN/signed zero');
        if (nullishPick(null, 1100) !== 5500 || nullishPick(undefined, 1100) !== 5500)
            throw Error('nullish branch null/undefined');
        if (nullishPick(7, 1100) !== 7700) throw Error('nullish branch non-null');
        if (optionalRead(null, 1100) !== 0 || optionalRead({x: 4}, 1100) !== 4400)
            throw Error('optional nullish branch');
        if (notNullishPick(null, 1100) !== 0 || notNullishPick(undefined, 1100) !== 0 ||
            notNullishPick(0, 1100) !== 1100) throw Error('not-nullish branch');
        if (shortDestructure({value: undefined}, 1100) !== 25300 ||
            shortDestructure({value: 2}, 1100) !== 2200)
            throw Error('undefined branch');
        if (longDestructure({value: undefined}, 1, 1100) !== 44000 ||
            longDestructure({value: 17}, 1, 1100) !== 18700) throw Error('long undefined branch');
        if (longNullishRhs(null, 1, 1100) !== 44000 ||
            longNullishRhs(undefined, 2, 1100) !== 88000 ||
            longNullishRhs(3, 1, 1100) !== 3300) throw Error('long nullish RHS');
        const computedKeyObject = new Array(41).fill(6);
        if (longOptionalKey(computedKeyObject, 1, 1100) !== 6600 ||
            longOptionalKey(null, 1, 1100) !== 0) throw Error('long optional computed key');

    "#;

    // JS-side assertions above provide the independent expected values in both
    // interpreter and JIT modes. The dump ties each requested opcode to this
    // fixture instead of treating unrelated native loop traffic as evidence.
    run(script, false, false);
    brimstone_serialized_heap::init();
    let options = Rc::new(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .print_bytecode(true)
            .dump_buffer(Some(Mutex::new(String::new())))
            .build()
            .unwrap(),
    );
    let cx = ContextBuilder::new()
        .set_options(options.clone())
        .build()
        .unwrap();
    let source = Rc::new(
        Source::new_for_string("<jit opcode expansion>", Wtf8String::from_str(script)).unwrap(),
    );
    let (result, stats) = cx.execute_then_drop(|mut cx| {
        let result = cx
            .evaluate_script(source)
            .map_err(|e| e.format(cx, &FormatOptions::default()));
        (result, cx.vm().jit_stats())
    });
    assert!(result.is_ok(), "JIT fixture failed: {result:?}");
    assert!(stats.native_entries > 0, "no native entry: {stats:?}");
    assert!(stats.native_instructions > 0, "no native instructions: {stats:?}");
    let dump = options.dump_buffer().unwrap().clone();
    let has_opcode = |opcode: &str| {
        dump.lines().any(|line| {
            line.split_once(": ").is_some_and(|(_, instruction)| {
                instruction.split_whitespace().next() == Some(opcode)
            })
        })
    };
    for opcode in [
        "LoadFromScope",
        "LoadConstant",
        "LoadGlobal",
        "LoadGlobalOrUnresolved",
        "StrictEqual",
        "StrictNotEqual",
        "JumpNotUndefined",
        "JumpNullish",
        "JumpNotNullish",
    ] {
        assert!(has_opcode(opcode), "fixture did not generate {opcode}: {dump}");
    }
    for opcode in [
        "JumpNotUndefinedConstant",
        "JumpNullishConstant",
        "JumpNotNullishConstant",
    ] {
        assert!(has_opcode(opcode), "long target fixture did not generate {opcode}: {dump}");
    }

    // Only one hot function runs per context, so its backedges demonstrate
    // that the native trace reached the comparison or branch inside the loop.
    let declarations = script.split("if (readScope(1100)").next().unwrap();
    for (name, invocation) in [
        ("JumpNotUndefined", "shortDestructure({value: undefined}, 1100)"),
        ("JumpNotUndefinedConstant", "longDestructure({value: 17}, 1, 1100)"),
        ("JumpNullish", "optionalRead(null, 1100)"),
        ("JumpNullishConstant", "longOptionalKey(null, 1, 1100)"),
        ("JumpNotNullish", "nullishPick(7, 1100)"),
        ("JumpNotNullishConstant", "longNullishRhs(3, 1, 1100)"),
        (
            "StrictEqual on flat strings",
            "strictEqual('abc'.repeat(9), 'abc'.repeat(9), 1100)",
        ),
    ] {
        with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
            eval_checked(cx, &format!("{declarations}\n{invocation};"));
            assert!(
                cx.vm().jit_backoff_stats().native_backedges > 0,
                "{name} did not reach a native backedge"
            );
        });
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
                    backoff.native_set_named_property_hits > 0,
                    "transition store was not handled natively: {backoff:?}"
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
                    stats.gc_repairs > 0 && stats.gc_bodies_survived > 0,
                    "GC did not repair/survive JIT caches: {stats:?}"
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
        function run(object, key) {
            for (let i = 0; i < 2000; i++) if (object[key] !== i) throw Error('missing value');
        }
        let calls = 0;
        const object = { get value() { return calls++; } };
    "#;
    let check = "calls = 0; run(object, 'value'); if (calls !== 2000) throw Error('getter count');";

    for profile in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_profitability_trials(false)
                .jit_stats(profile)
                .jit_read_tier(Some(JitReadTier::Own)),
            |mut cx| {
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
                    .find(|row| row.opcode == "GetProperty" && row.exits > 8)
                    .expect("missing repeated GetProperty exit profile")
                    .clone();
                assert_eq!(row.reason, 3);
                assert!(row.exit_pc > row.entry_pc);
                assert!(row.completed_bytecodes > 0 && row.completed_bytecodes <= 8 * row.exits);

                Heap::run_gc(cx, GcType::Normal);
                assert!(cx.vm().jit_stats().gc_repairs > stats.gc_repairs);
                eval_checked(cx, check);
                let profiles = cx.vm().jit_exit_profiles();
                // The body survives the GC: the same code id keeps
                // accumulating exits, with no recompiled successor.
                let old = profiles
                    .iter()
                    .find(|old| old.code_id == row.code_id && old.exit_pc == row.exit_pc)
                    .expect("lost exit profile after GC");
                assert!(old.exits > row.exits, "{old:?} vs {row:?}");
                assert!(!profiles.iter().any(|new| {
                    new.code_id != row.code_id
                        && new.entry_pc == row.entry_pc
                        && new.exit_pc == row.exit_pc
                        && new.opcode == row.opcode
                        && new.reason == row.reason
                }));
            },
        );
    }
}

#[test]
fn adaptive_backoff_recovers_after_same_entry_short_unsupported_exits() {
    // A one-iteration loop reaches the same unsupported GetProperty after no native
    // backedge. Increasing the trip count to two preserves the bytecode entry
    // and exit but makes a successful attempt execute one native backedge.
    let setup = r#"
        function recover(n, object, key) {
            let i = 0;
            while (i < n) {
                i++;
            }
            return i + (object[key] ? 1 : 0);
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
                .jit_profitability_trials(false)
                .jit_stats(true)
                .jit_read_tier(Some(JitReadTier::Own))
                .jit_adaptive_backoff(adaptive),
            |mut cx| {
                eval_checked(
                    cx,
                    &format!("const object = {{ get value() {{ return true; }} }};\n{setup}"),
                );
                for _ in 0..973 {
                    eval_checked(
                        cx,
                        "if (recover(1, object, 'value') !== 2) throw Error('short miss');",
                    );
                }
                let before = cx.vm().jit_stats();
                let before_backoff = cx.vm().jit_backoff_stats();
                let profiles = cx.vm().jit_exit_profiles();
                let row = profiles
                    .iter()
                    .find(|row| row.opcode == "GetProperty" && row.reason == 3)
                    .unwrap_or_else(|| panic!("short loop did not produce the expected GetProperty exit: {profiles:?}; {before:?}"));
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
                    eval_checked(
                        cx,
                        "if (recover(2, object, 'value') !== 3) throw Error('productive loop');",
                    );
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
                    .find(|row| row.opcode == "GetProperty" && row.reason == 3)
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
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::Own)),
        |mut cx| {
            eval_checked(
                cx,
                r#"
            function run(note, key) {
                let total = 0;
                for (let i = 0; i < 10000; i++) {
                    total += i;
                    if (i >= 9999) total += note[key];
                }
                return total;
            }
            const note = { get value() { return 1; } };
            if (run(note, 'value') !== 49995001) throw Error('numeric loop');
        "#,
            );
            let stats = cx.vm().jit_stats();
            assert!(stats.native_instructions > 10000 && stats.budget_exits > 1, "{stats:?}");
            assert!(
                cx.vm().jit_exit_profiles().iter().any(|row| {
                    row.reason == 3 && row.opcode == "GetProperty" && row.exits == 1
                })
            );
            assert_eq!(cx.vm().jit_backoff_stats().suppressed_entries, 0);
        },
    );
}

#[test]
fn unsupported_loop_entry_is_rejected_without_disabling_other_entries_in_function() {
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::Own)),
        |mut cx| {
            eval_checked(
                cx,
                r#"
            function mixedEntries(object, unsupported, key) {
                let i = 0, total = 0;
                if (unsupported) {
                    // The loop header starts at GetProperty. This offset
                    // must be rejected before the other loop in this function runs.
                    while (object[key] > i) i++;
                } else {
                    // This distinct header starts at LoadImmediate and remains eligible.
                    while (i < 2000) { total += i; i++; }
                }
                return total;
            }
            if (mixedEntries({ limit: 2000 }, true, 'limit') !== 0) throw Error('unsupported loop');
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

            eval_checked(
                cx,
                "if (mixedEntries({}, false, 'limit') !== 1999000) throw Error('supported loop');",
            );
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
        },
    );
}

#[test]
fn two_hot_loop_headers_share_one_body_and_keep_distinct_entry_pcs() {
    let script = r#"
        function choose(first) {
            let i = 0, value = 0;
            if (first) {
                while (i < 320) { value += i; i++; }
            } else {
                while (i < 320) { value += 3; i++; }
            }
            return value;
        }
        if (choose(true) !== 51040 || choose(false) !== 960) throw Error('loop result');
    "#;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, script);
        let stats = cx.vm().jit_stats();
        assert_eq!(stats.compilations, 1, "{stats:?}");
        assert_eq!(stats.cache_peak_entries, 1);
        assert!(stats.shared_osr_entries > 0, "{stats:?}");
        let exits = cx.vm().jit_exit_profiles();
        assert!(
            exits.iter().any(|a| exits.iter().any(|b| {
                a.code_id == b.code_id
                    && a.entry_pc != b.entry_pc
                    && a.native_backedges_to_entry > 0
                    && b.native_backedges_to_entry > 0
            })),
            "{exits:?}"
        );
    });
}

#[test]
fn function_entry_reuses_an_osr_compilation() {
    let definition = r#"
        function warmed(x) {
            x += 1; x += 2; x += 3; x += 4;
            x += 5; x += 6; x += 7; x += 8;
            if (x > 36) {
                for (let i = 0; i < 320; i++) x += 3;
            }
            return x;
        }
        if (warmed(1) !== 997) throw Error('loop result');
    "#;
    let calls = "if (warmed(0) !== 36) throw Error('wrong entry label');".repeat(128);
    run(&format!("{definition}{calls}"), false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, definition);
        let first = cx.vm().jit_stats();
        assert!(first.osr_entries > 0 && first.function_entries == 0, "{first:?}");
        eval_checked(cx, &calls);
        let shared = cx.vm().jit_stats();
        assert!(shared.function_entries > 0, "{shared:?}");
        assert_eq!(shared.function_compilations, 0);
        assert_eq!(shared.compilations, 1);
        assert_eq!(shared.cache_peak_code_bytes, first.cache_peak_code_bytes);
    });
}

#[test]
fn cached_only_function_warmup_requires_an_osr_body() {
    const CHILD: &str = "BRIMSTONE_TEST_CACHED_ONLY_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rust::jit::cached_only_function_warmup_requires_an_osr_body",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("BRIMSTONE_JIT_FUNCTION_CACHED_ONLY", "1")
            .env("BRIMSTONE_JIT_FUNCTION_THRESHOLD", "3")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "cached-only subprocess failed: {stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "child test did not run: {stdout}\n{stderr}");
        return;
    }

    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            function cachedOnly(x) {
                x += 1; x += 2; x += 3; x += 4;
                x += 5; x += 6; x += 7; x += 8;
                if (x > 36) { for (let i = 0; i < 320; i++) x += 3; }
                return x;
            }
        "#,
        );
        let call = "if (cachedOnly(0) !== 36) throw Error('wrong result');";
        eval_checked(cx, &call.repeat(12));
        let cold = cx.vm().jit_stats();
        assert_eq!(cold.compilations, 0, "{cold:?}");
        assert_eq!(cold.function_entries, 0, "{cold:?}");
        assert_eq!(cold.rejected_functions, 0, "{cold:?}");

        eval_checked(cx, "if (cachedOnly(1) !== 997) throw Error('OSR');");
        let osr = cx.vm().jit_stats();
        assert!(osr.osr_entries > 0, "{osr:?}");
        assert_eq!(osr.function_compilations, 0, "{osr:?}");
        eval_checked(cx, &call.repeat(2));
        assert_eq!(cx.vm().jit_stats().function_entries, 0);
        eval_checked(cx, call);
        let shared = cx.vm().jit_stats();
        assert!(shared.function_entries > 0, "{shared:?}");
        assert_eq!(shared.function_compilations, 0, "{shared:?}");
        assert_eq!(shared.compilations, osr.compilations, "{shared:?}");
        // Admission and the OSR body survive GC: function entry
        // resumes immediately, with no re-warmup or recompile.
        Heap::run_gc(cx, GcType::Normal);
        eval_checked(cx, &call.repeat(4));
        let after_gc = cx.vm().jit_stats();
        assert!(after_gc.function_entries > shared.function_entries, "{after_gc:?}");
        assert_eq!(after_gc.function_compilations, 0, "{after_gc:?}");
        assert_eq!(after_gc.compilations, shared.compilations, "{after_gc:?}");
        assert!(after_gc.gc_bodies_survived > shared.gc_bodies_survived, "{after_gc:?}");
        eval_checked(cx, "if (cachedOnly(1) !== 997) throw Error('OSR after GC');");
        let recompiled = cx.vm().jit_stats();
        assert!(recompiled.native_entries > after_gc.native_entries, "{recompiled:?}");
        assert_eq!(recompiled.compilations, shared.compilations, "{recompiled:?}");
    });
}

#[test]
fn define_named_property_miss_before_warmup_feedback() {
    // Compiling at the first call means no transition IC is seeded, so the
    // first DefineNamedProperty misses. That miss must take the generic
    // effectful path, not the SetNamedProperty-only miss helper.
    const CHILD: &str = "BRIMSTONE_TEST_DEFINE_MISS_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rust::jit::define_named_property_miss_before_warmup_feedback",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("BRIMSTONE_JIT_FUNCTION_THRESHOLD", "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "define-miss subprocess failed: {stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "child test did not run: {stdout}\n{stderr}");
        return;
    }

    run(
        "function f(v) { const o = { x: v, y: v + 1 }; return o.x + o.y; }
         let t = 0;
         for (let k = 0; k < 200; k++) t += f(k);
         if (t !== 40000) throw Error('wrong result ' + t);",
        false,
        false,
    );
}

#[test]
fn speculative_small_callee_inlining() {
    // A (trivial this-prop get), B (leaf add, method inc with
    // this-prop store, closure scope counter), and C (partial fib
    // base case), plus guard-miss paths: double/overflow/string
    // arguments, a polymorphic call site, and a receiver shape
    // change. Stats mode disables inlining, so run without it.
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(
            cx,
            r#"
            function check(name, got, want) {
                if (got !== want) throw Error(name + " got " + got + " want " + want);
            }
            function add(a, b) { return a + b; }
            function callLoop(n) {
                function inner(a, b) { return a + b; }
                let s = 0;
                for (let i = 0; i < n; i++) s = inner(s, i & 7);
                return s;
            }
            check("callLoop", callLoop(100000), 350000);
            check("callLoop again", callLoop(100000), 350000);
            check("add double", add(1.5, 2), 3.5);
            check("add overflow", add(2147483647, 1), 2147483648);
            check("add string", add("a", "b"), "ab");
            function mul(a, b) { return a * b; }
            let f = add, t = 0;
            for (let i = 0; i < 100000; i++) { if (i === 50000) f = mul; t = f(2, 3); }
            check("poly", t, 6);
            const o = { v: 1, inc(d) { this.v += d; return this.v; } };
            let u = 0;
            for (let i = 0; i < 100000; i++) u += o.inc(1) & 15;
            check("method", u + o.v, 850001);
            const p = { v: 10, w: 0, inc: o.inc };
            check("method shape2", p.inc(5), 15);
            const q = { v: 7, get() { return this.v; } };
            let qs = 0;
            for (let i = 0; i < 100000; i++) qs += q.get();
            check("trivial", qs, 700000);
            function make() { let c = 0; return () => { c += 1; return c; }; }
            const inc = make();
            let cs = 0;
            for (let i = 0; i < 100000; i++) cs += inc() & 7;
            check("closure", cs, 350000);
            const inc2 = make();
            check("closure2", inc2() + inc2(), 3);
            function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
            check("fib", fib(20), 6765);
            function id(a, b) { return b; }
            let ids = 0;
            for (let i = 0; i < 100000; i++) ids += id(i) === undefined ? 1 : 0;
            check("missing arg", ids, 100000);
            "#,
        );
    });
}

#[test]
fn callback_fusion_map() {
    // Phase 1 map fusion: dense SMI/double, holes (resume),
    // length mutation, thisArg, species subclass and override,
    // callback exception, polymorphic callback site, non-array
    // receiver. Stats mode disables fusion, so run without it.
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(
            cx,
            r#"
            function check(name, got, want) {
                if (got !== want) throw Error(name + " got " + got + " want " + want);
            }
            function runMap(a, f, thisArg) {
                let s = 0;
                for (let r = 0; r < 200; r++) {
                    const b = thisArg === undefined ? a.map(f) : a.map(f, thisArg);
                    s += b.length + (b[0] || 0);
                }
                return s;
            }
            const doubles = [];
            for (let i = 0; i < 500; i++) doubles.push(i * 1.5);
            check("double map", runMap(doubles, x => x * 2 + 1), 200 * 501);
            const smis = [1, 2, 3, 4];
            check("smi map", runMap(smis, x => x * x), 200 * 5);
            const holes = [1, , 3];
            let holeResult;
            for (let r = 0; r < 200; r++) holeResult = holes.map(x => x * 2);
            check("holes length", holeResult.length, 3);
            check("holes absent", 1 in holeResult, false);
            check("holes value", holeResult[2], 6);
            // Length snapshot: pushes during callback are not visited.
            const grow = [1, 2, 3];
            let visited = 0;
            for (let r = 0; r < 200; r++) {
                visited = 0;
                grow.length = 3;
                grow.map(x => { visited++; grow.push(9); return x; });
            }
            check("length snapshot", visited, 3);
            // Shrink during callback: later indices become holes.
            const shrink = [1, 2, 3, 4];
            let shrunk;
            for (let r = 0; r < 200; r++) {
                shrink.length = 4;
                shrunk = shrink.map((x, i) => { if (i === 0) shrink.length = 2; return x * 10; });
            }
            check("shrink length", shrunk.length, 4);
            check("shrink hole", 3 in shrunk, false);
            check("thisArg", runMap([1, 2], function(x) { return x + this.v; }, { v: 10 }), 200 * 13);
            class MyArr extends Array {}
            let speciesOk = false;
            for (let r = 0; r < 200; r++) {
                speciesOk = new MyArr(1, 2).map(x => x + 1) instanceof MyArr;
            }
            check("species subclass", speciesOk, true);
            class NoSpecies extends Array {
                static get [Symbol.species]() { return Array; }
            }
            let noSpeciesOk = false;
            for (let r = 0; r < 200; r++) {
                const out = new NoSpecies(1, 2).map(x => x + 1);
                noSpeciesOk = out instanceof Array && !(out instanceof NoSpecies);
            }
            check("species override", noSpeciesOk, true);
            // Callback exception mid-loop (resume path).
            let threw = 0;
            for (let r = 0; r < 200; r++) {
                try {
                    [1, 2, 3].map(x => { if (x === 2) throw Error("boom"); return x; });
                } catch (e) { threw++; }
            }
            check("exception", threw, 200);
            // Polymorphic callback site.
            let poly = 0;
            const cbs = [x => x + 1, x => x + 2];
            for (let r = 0; r < 400; r++) poly += [10].map(cbs[r & 1])[0];
            check("poly callback", poly, 200 * 11 + 200 * 12);
            // Non-array receiver misses to generic.
            let arrayLike = 0;
            for (let r = 0; r < 200; r++) {
                arrayLike += Array.prototype.map.call({ 0: 5, 1: 6, length: 2 }, x => x * 2)[1];
            }
            check("array-like", arrayLike, 200 * 12);
            // Index/array arguments.
            let idx = 0;
            for (let r = 0; r < 200; r++) {
                idx += [7, 8].map((x, i, a) => x + i + a.length)[1];
            }
            check("index arg", idx, 200 * 11);
            "#,
        );
    });
}

#[test]
fn callback_fusion_phase2_methods() {
    // Phase 2 descriptors: filter/forEach/reduce/reduceRight/
    // some/every/find/findIndex. Dense/holes/mutation/thisArg/
    // species/early-exit counts/reduce empty+initial/exception/
    // polymorphic callback. Stats mode disables fusion.
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(
            cx,
            r#"
            function check(name, got, want) {
                if (got !== want) throw Error(name + " got " + got + " want " + want);
            }
            function rep(f) { let v; for (let r = 0; r < 200; r++) v = f(); return v; }
            check("filter", rep(() => [1,2,3,4,5].filter(x => x % 2 === 0).join(",")), "2,4");
            check("filter holes", rep(() => [1,,3,,5].filter(x => x > 1).join(",")), "3,5");
            check("filter truthy", rep(() => [0,1,"","a",null,2].filter(x => x).join(",")), "1,a,2");
            check("filter thisArg", rep(() => [1,2,3].filter(function(x) { return x > this.v; }, {v:1}).join(",")), "2,3");
            class MyArr extends Array {}
            check("filter species", rep(() => new MyArr(1,2,3).filter(x => x > 1) instanceof MyArr), true);
            class NoSpecies extends Array { static get [Symbol.species]() { return Array; } }
            check("filter species override", rep(() => {
                const o = new NoSpecies(1,2,3).filter(x => x > 1);
                return o instanceof Array && !(o instanceof NoSpecies);
            }), true);
            const grow = [1,2,3]; let visited = 0;
            for (let r = 0; r < 200; r++) {
                visited = 0; grow.length = 3;
                grow.filter(x => { visited++; grow.push(9); return true; });
            }
            check("filter snapshot", visited, 3);
            const shrink = [1,2,3,4]; let shrunk;
            for (let r = 0; r < 200; r++) {
                shrink.length = 4;
                shrunk = shrink.filter((x, i) => { if (i === 0) shrink.length = 2; return true; });
            }
            check("filter shrink", shrunk.join(","), "1,2");
            let threw = 0;
            for (let r = 0; r < 200; r++) {
                try { [1,2,3].filter(x => { if (x === 2) throw Error("b"); return true; }); }
                catch (e) { threw++; }
            }
            check("filter exception", threw, 200);
            const cbs = [x => x > 1, x => x > 2]; let poly = 0;
            for (let r = 0; r < 400; r++) poly += [1,2,3].filter(cbs[r & 1]).length;
            check("filter poly", poly, 200 * 2 + 200 * 1);
            check("filter array-like", rep(() =>
                Array.prototype.filter.call({0:5,1:6,length:2}, x => x > 5).join(",")), "6");
            check("forEach ret", rep(() => [1].forEach(x => x)), undefined);
            let feh = [];
            for (let r = 0; r < 200; r++) { feh = []; [1,,3].forEach(x => { feh.push(x); return x; }); }
            check("forEach holes", feh.join(","), "1,3");
            check("reduce", rep(() => [1,2,3,4].reduce((a, x) => a + x, 100)), 110);
            check("reduce noinit", rep(() => [1,2,3,4].reduce((a, x) => a + x)), 10);
            check("reduce holes", rep(() => [1,,3,,5].reduce((a, x) => a + x, 0)), 9);
            check("reduce index", rep(() => [10,10,10].reduce((a, x, i) => a + x + i, 0)), 33);
            check("reduce empty init", rep(() => [].reduce((a, x) => a + x, 42)), 42);
            let emptyThrew = 0;
            for (let r = 0; r < 200; r++) { try { [].reduce((a, x) => a + x); } catch (e) { emptyThrew++; } }
            check("reduce empty throws", emptyThrew, 200);
            let holeThrew = 0;
            for (let r = 0; r < 200; r++) { try { [,].reduce((a, x) => a + x); } catch (e) { holeThrew++; } }
            check("reduce all-hole throws", holeThrew, 200);
            check("reduceRight", rep(() => [1,2,3].reduceRight((a, x) => a * 10 + x, 0)), 321);
            check("reduceRight noinit", rep(() => [1,2,3].reduceRight((a, x) => a * 10 + x)), 321);
            check("some", rep(() => [1,2,3].some(x => x === 2)), true);
            check("some miss", rep(() => [1,2,3].some(x => x === 9)), false);
            check("some holes", rep(() => [,,].some(x => true)), false);
            check("every", rep(() => [2,4].every(x => x % 2 === 0)), true);
            check("every fail", rep(() => [2,3].every(x => x % 2 === 0)), false);
            check("every holes", rep(() => [,,].every(x => false)), true);
            let calls = 0;
            for (let r = 0; r < 200; r++) { calls = 0; [1,2,3,4].some(x => { calls++; return x === 2; }); }
            check("some early exit count", calls, 2);
            for (let r = 0; r < 200; r++) { calls = 0; [2,4,5,6].every(x => { calls++; return x % 2 === 0; }); }
            check("every early exit count", calls, 3);
            check("find", rep(() => [1,2,3].find(x => x > 1)), 2);
            check("find miss", rep(() => [1,2].find(x => x > 9)), undefined);
            let findCalls = 0;
            for (let r = 0; r < 200; r++) { findCalls = 0; [1,,3].find(x => { findCalls++; return x === undefined; }); }
            check("find hole visited", findCalls, 2);
            check("findIndex", rep(() => [1,2,3].findIndex(x => x > 1)), 1);
            check("findIndex miss", rep(() => [1,2].findIndex(x => x > 9)), -1);
            check("findIndex hole", rep(() => [1,,3].findIndex(x => x === undefined)), 1);
            check("strict nan", rep(() => [NaN,1].filter(x => x === x).join(",")), "1");
            check("strict negzero", rep(() => [0].some(x => x === -0)), true);
            check("strict string", rep(() => ["a","b"].filter(x => x === "a").join(",")), "a");
            "#,
        );
    });
}

#[test]
fn callback_fusion_budget_refill_large_array() {
    // A single fusion call over a large array crosses many budget
    // refills (8192 slice, charge >= 4/iter) and must stay native
    // with exact results; a type change past a refill boundary
    // misses to the resume helper, and GC stress at refill
    // safepoints resumes safely with rooted state.
    let script = r#"
        function check(name, got, want) {
            if (got !== want) throw Error(name + " got " + got + " want " + want);
        }
        const a = [];
        for (let i = 0; i < 5000; i++) a.push(i % 1000);
        function mapRun(n) { let s = 0; for (let r = 0; r < n; r++) s += a.map(x => x * 2 + 1)[4999]; return s; }
        function filterRun(n) { let s = 0; for (let r = 0; r < n; r++) s += a.filter(x => x % 3 === 0).length; return s; }
        function reduceRun(n) { let s = 0; for (let r = 0; r < n; r++) s += a.reduce((acc, x) => acc + x, 0) % 100000; return s; }
        check("map large", mapRun(200), 200 * 1999);
        check("filter large", filterRun(200), 200 * 1670);
        check("reduce large", reduceRun(200), 200 * 97500);
        // Type change well past several refill boundaries: the plan
        // misses there and resume finishes with full semantics.
        const mixed = a.slice();
        mixed[3000] = "7";
        function mixedRun(n) { let t; for (let r = 0; r < n; r++) t = mixed.map(x => x + 1); return t; }
        const tail = mixedRun(200);
        check("mixed before", tail[2999], 1000);
        check("mixed at", tail[3000], "71");
        check("mixed after", tail[4999], 1000);
        // Hole introduced past a refill boundary resumes and the
        // result keeps the hole.
        const holed = a.slice();
        delete holed[4000];
        function holedRun(n) { let t; for (let r = 0; r < n; r++) t = holed.map(x => x + 1); return t; }
        const holeResult = holedRun(200);
        check("hole absent", 4000 in holeResult, false);
        check("hole after", holeResult[4999], 1000);
    "#;
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(cx, script);
        assert!(
            cx.vm().jit_stats().fusion_budget_refills > 100,
            "expected many refills: {:?}",
            cx.vm().jit_stats()
        );
    });
    // GC stress: refill safepoints collect and resume in Rust.
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn map_set_builtin_inline_cache() {
    // Map/Set prototype methods take the builtin identity IC (bit 26)
    // plus helper path. SameValueZero keys, subclass receivers,
    // overridden methods, and wrong receivers must keep generic
    // semantics. Stats mode disables the IC, so run without it.
    let script = r#"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        let out = 0;
        for (let k = 0; k < 200; k++) {
            const m = new Map(), s = new Set();
            for (let i = 0; i < 100; i++) {
                const key = "k" + (i % 20);
                m.set(key, (m.get(key) || 0) + i);
                s.add(i % 30);
            }
            check("map size", m.size === 20);
            check("set size", s.size === 30);
            check("has", m.has("k3") && !m.has("nope") && s.has(7));
            check("delete", m.delete("k3") && !m.delete("k3") && s.delete(7));
            m.set(NaN, 1);
            check("nan key", m.get(NaN) === 1);
            m.set(-0, 2);
            check("-0 key", m.get(0) === 2 && m.get(-0) === 2);
            const o = {};
            m.set(o, 3);
            check("object key", m.get(o) === 3 && m.get({}) === undefined);
            s.add(NaN);
            check("set nan", s.has(NaN));
            let c = 0;
            for (const [key, v] of m) {
                if (c++ === 0) { m.set("new", 9); m.delete("k1"); }
                out += 1;
            }
            check("iter mutation", m.get("new") === 9);
        }
        class MyMap extends Map {}
        const mm = new MyMap();
        for (let i = 0; i < 100; i++) mm.set(i, i * 2);
        check("subclass", mm.get(50) === 100);
        let threw = 0;
        try { Map.prototype.get.call({}, 1); } catch (e) { threw++; }
        try { Set.prototype.add.call([], 1); } catch (e) { threw++; }
        check("wrong receiver", threw === 2);
        const m2 = new Map();
        m2.get = function (k) { return 42; };
        let t = 0;
        for (let i = 0; i < 100; i++) t += m2.get(i);
        check("override", t === 4200);
        if (out !== 4400) throw Error("out " + out);
    "#;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn map_set_string_key_fast_path() {
    // Fresh flat string keys take the no-handle fast path; a new
    // entry stores the caller's own key object. Growth past
    // capacity, delete/reinsert, long and two-byte keys keep
    // generic semantics.
    let script = r#"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        const src = [];
        for (let i = 0; i < 50; i++) src.push("xxk" + i + "yy");
        let out = 0;
        for (let k = 0; k < 200; k++) {
            const m = new Map(), s = new Set();
            for (let i = 0; i < 200; i++) {
                const key = src[i % 50].slice(2, 2 + ("k" + (i % 50)).length);
                m.set(key, (m.get(key) || 0) + i);
                s.add(src[i % 50].slice(2, 2 + ("k" + (i % 50)).length));
            }
            check("size", m.size === 50 && s.size === 50);
            out += m.get("k7") % 97;
        }
        // Stored key identity is the caller's object, even when an
        // equal string was probed earlier.
        const m2 = new Map();
        const warm = "xxidentityyy".slice(2, 10);
        m2.set(warm, 1);
        m2.delete("identity");
        const mine = "xxidentityyy".slice(2, 10);
        m2.set(mine, 2);
        check("key identity", [...m2.keys()][0] === mine);
        const s2 = new Set();
        s2.add("xxidentityyy".slice(2, 10));
        s2.delete("identity");
        s2.add(mine);
        check("set identity", [...s2][0] === mine);
        // Growth / rehash and delete-reinsert cycles.
        const big = new Map(), bigSet = new Set();
        for (let i = 0; i < 500; i++) { big.set("key" + i, i); bigSet.add("key" + i); }
        for (let i = 0; i < 500; i += 2) { big.delete("key" + i); bigSet.delete("key" + i); }
        for (let i = 0; i < 500; i += 2) { big.set("key" + i, i * 10); bigSet.add("key" + i); }
        check("growth", big.size === 500 && bigSet.size === 500);
        check("growth values", big.get("key4") === 40 && big.get("key5") === 5);
        const long = "x".repeat(100) + "tail";
        big.set(long, 7);
        check("long key", big.get("x".repeat(100) + "tail") === 7);
        big.set("\u65e5\u672c\u8a9e", 8);
        check("two-byte key", big.get("\u65e5\u672c\u8a9e") === 8);
        if (out <= 0) throw Error("out " + out);
    "#;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn callback_fusion_string_method_and_arg_length() {
    // StringMethod plan ops (toUpperCase/toLowerCase/trim family)
    // and GetArgLength in fusion callbacks. Prepare validates
    // String.prototype identity per fusion call, so overrides are
    // observed generically; non-string elements miss to resume.
    let script = r##"
        function check(name, got, want) {
            if (got !== want) throw Error(name + " got " + got + " want " + want);
        }
        function run(n) {
            const words = ["AbC", " dEf ", "GHI", "\u00df", "\ufb00", "\u0130", "  x  ", ""];
            let out = "";
            for (let k = 0; k < n; k++) {
                out = words.map(w => w.toUpperCase()).join("|");
                out += "#" + words.map(w => w.toLowerCase()).join("|");
                out += "#" + words.map(w => w.trim()).join("|");
                out += "#" + words.map(w => w.trimStart()).join("|");
                out += "#" + words.filter(w => w.length > 2).join("|");
                out += "#" + words.map(w => w.length).join(",");
            }
            return out;
        }
        const expected = run(1);
        check("basic", run(2000), expected);
        const origUpper = String.prototype.toUpperCase;
        String.prototype.toUpperCase = function() { return "OVERRIDE"; };
        check("override", run(2000).split("#")[0],
              Array(8).fill("OVERRIDE").join("|"));
        String.prototype.toUpperCase = origUpper;
        check("restored", run(2000), expected);
        delete String.prototype.trim;
        let trimThrew = false;
        try { run(10); } catch (e) { trimThrew = e instanceof TypeError; }
        check("deleted trim throws", trimThrew, true);
        // Non-string elements: length misses to generic semantics.
        function mixed(n) {
            const a = ["ab", 12, "cd"];
            let o = "";
            for (let k = 0; k < n; k++) o = a.map(w => w.length).join(",");
            return o;
        }
        check("mixed length", mixed(2000), "2,,2");
        function arrLen(n) {
            const a = [[1, 2], [3], []];
            let o = "";
            for (let k = 0; k < n; k++) o = a.map(w => w.length).join(",");
            return o;
        }
        check("array length", arrLen(2000), "2,1,0");
        let threw = false;
        try { [1, 2].map(w => w.toUpperCase()); }
        catch (e) { threw = e instanceof TypeError; }
        check("number receiver throws", threw, true);
    "##;
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(cx, script);
    });
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn helper_handle_scope_no_accumulation() {
    // Generated-code helpers (sort driver, fusion prepare/resume,
    // effectful/call bytecode, string-key paths) run inside the
    // dispatch handle scope; each now pops its own handles on exit,
    // escaping only a thrown value. Interleaving handle-heavy sort /
    // fusion work with allocation-heavy tree building must stay
    // correct, and thrown sentinels must keep identity through the
    // helper error path, including under GC stress.
    let script = r#"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        const sentinel = { tag: "sentinel" };
        function sortObjects(n) {
            let out = 0;
            for (let k = 0; k < n; k++) {
                const a = [];
                let seed = 1234567 + k;
                for (let i = 0; i < 300; i++) {
                    seed = (seed * 1103515245 + 12345) & 0x7fffffff;
                    a.push({ v: seed % 10000, i });
                }
                a.sort((x, y) => x.v - y.v || x.i - y.i);
                out += a[0].v + a[150].v + a[299].v;
            }
            return out;
        }
        function treeSum(n) {
            function build(depth, v) {
                if (depth === 0) return { v, left: null, right: null };
                return { v, left: build(depth - 1, v * 2 + 1),
                         right: build(depth - 1, v * 2 + 2) };
            }
            function sum(node) {
                if (node === null) return 0;
                return node.v + sum(node.left) + sum(node.right);
            }
            let out = 0;
            for (let k = 0; k < n; k++) out += sum(build(9, k % 7)) % 100000;
            return out;
        }
        let total = 0;
        for (let round = 0; round < 12; round++) {
            total += sortObjects(60);
            total += treeSum(40);
            const mapped = [1, 2, 3, 4, 5].map(x => x * 2 + 1);
            check("map", mapped.join() === "3,5,7,9,11");
            const o = {};
            for (let i = 0; i < 30; i++) o["k" + i] = i;
            check("strkey", o["k" + 29] === 29);
        }
        check("total", total > 0);
        // Thrown identity through sort comparator fallback, fusion
        // resume, and effectful getter paths.
        let caught = null;
        try {
            const a = [];
            for (let i = 0; i < 100; i++) a.push({ v: 100 - i });
            a.sort((x, y) => { if (x.v === 50) throw sentinel; return x.v - y.v; });
        } catch (e) { caught = e; }
        check("sort throw identity", caught === sentinel);
        caught = null;
        try {
            const a = new Array(50).fill(1);
            a[25] = undefined;
            a.map(x => { if (x === undefined) throw sentinel; return x; });
        } catch (e) { caught = e; }
        check("fusion throw identity", caught === sentinel);
        caught = null;
        const evil = {};
        Object.defineProperty(evil, "boom", { get() { throw sentinel; } });
        function readBoom(o, n) {
            let s = 0;
            for (let i = 0; i < n; i++) s += o.boom;
            return s;
        }
        try { readBoom(evil, 200); } catch (e) { caught = e; }
        check("getter throw identity", caught === sentinel);
    "#;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(cx, script);
    });
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn callback_fusion_sort_comparator_stub() {
    // Phase 3 sort fusion: dense-array sort with a small pure
    // comparator runs the Rust merge driver with a native
    // comparator stub (arg-prop reads via shape guards, logical
    // tiebreak via general truthiness). Misses fall back per
    // comparison or to the generic builtin before any mutation.
    // Stats mode disables fusion, so run without it.
    let script = r#"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        function run(n) {
            let out = 0;
            for (let k = 0; k < n; k++) {
                const a = [];
                let seed = 1234567 + k;
                for (let i = 0; i < 300; i++) {
                    seed = (seed * 1103515245 + 12345) & 0x7fffffff;
                    a.push({ v: seed % 10000, i });
                }
                a.sort((x, y) => x.v - y.v || x.i - y.i);
                for (let i = 1; i < 300; i++)
                    check("sorted", a[i-1].v < a[i].v ||
                          (a[i-1].v === a[i].v && a[i-1].i < a[i].i));
                out += a[0].v + a[150].v + a[299].v;
            }
            return out;
        }
        check("checksum", run(50), run(50));
        // Stability with equal keys.
        for (let k = 0; k < 20; k++) {
            const a = [];
            for (let i = 0; i < 100; i++) a.push({ v: i % 5, i });
            a.sort((x, y) => x.v - y.v);
            for (let i = 1; i < 100; i++)
                check("stable", a[i-1].v < a[i].v ||
                      (a[i-1].v === a[i].v && a[i-1].i < a[i].i));
        }
        // Holes and undefined sort last; tail indices deleted.
        for (let k = 0; k < 20; k++) {
            const a = [3, , 1, undefined, 2, ,];
            a.sort((x, y) => x - y);
            check("holes", a.length === 6 && a[0] === 1 && a[1] === 2 &&
                  a[2] === 3 && a[3] === undefined && !(4 in a) && !(5 in a));
        }
        // NaN comparator result is Equal (stable order kept).
        for (let k = 0; k < 20; k++) {
            const a = [3, 1, 2];
            a.sort((x, y) => NaN);
            check("nan", a.join() === "3,1,2");
        }
        // Non-number comparator result coerces via ToNumber.
        for (let k = 0; k < 20; k++) {
            const a = [3, 1, 2];
            a.sort((x, y) => ({ valueOf() { return x - y; } }));
            check("coerce", a.join() === "1,2,3");
        }
        // Exception mid-sort leaves the array unwritten.
        for (let k = 0; k < 20; k++) {
            const a = [5, 4, 3, 2, 1];
            let n = 0;
            try {
                a.sort((x, y) => { if (++n > 3) throw Error("boom"); return x - y; });
                check("throw", false);
            } catch (e) { check("throw msg", e.message === "boom"); }
            check("throw unchanged", a.join() === "5,4,3,2,1");
        }
        // Mutation during comparator.
        for (let k = 0; k < 20; k++) {
            const a = [3, 1, 2];
            a.sort((x, y) => { a.push(99); return x - y; });
            check("mutate", a[0] === 1 && a[1] === 2 && a[2] === 3);
        }
        // Polymorphic comparator site.
        const cmps = [(x, y) => x - y, (x, y) => y - x];
        for (let k = 0; k < 40; k++) {
            const a = [3, 1, 2];
            a.sort(cmps[k % 2]);
            check("poly", k % 2 ? a.join() === "3,2,1" : a.join() === "1,2,3");
        }
        // String comparator misses to generic per comparison.
        for (let k = 0; k < 20; k++) {
            const a = ["b", "a", "c"];
            a.sort((x, y) => x < y ? -1 : x > y ? 1 : 0);
            check("strcmp", a.join() === "a,b,c");
        }
        // Getter property comparator never hits the shape guard.
        for (let k = 0; k < 20; k++) {
            let calls = 0;
            const mk = v => ({ get v() { calls++; return v; } });
            const a = [mk(3), mk(1), mk(2)];
            a.sort((x, y) => x.v - y.v);
            check("getter", a[0].v === 1 && calls > 0);
        }
        // Frozen array throws; non-function comparator TypeErrors;
        // default sort excluded; array-like receiver goes generic.
        for (let k = 0; k < 20; k++) {
            let threw = false;
            try { Object.freeze([3, 1, 2]).sort((x, y) => x - y); }
            catch (e) { threw = true; }
            check("frozen", threw);
            const o = { 0: 3, 1: 1, 2: 2, length: 3 };
            Array.prototype.sort.call(o, (x, y) => x - y);
            check("arraylike", o[0] === 1 && o[2] === 3);
        }
        let typeThrew = false;
        try { [2, 1].sort(42); } catch (e) { typeThrew = e instanceof TypeError; }
        check("nonfn", typeThrew);
        const d = [10, 9, 80];
        d.sort();
        check("default", d.join() === "10,80,9");
        // Double bitwise operands (LCG seed shape).
        let seed = 1234567, acc = 0;
        for (let i = 0; i < 100000; i++) {
            seed = (seed * 1103515245 + 12345) & 0x7fffffff;
            acc += seed % 1000;
        }
        check("lcg", acc > 0 && (NaN | 0) === 0 && (-1.5 | 0) === -1 &&
              (-1 >>> 0) === 4294967295 && (Infinity | 0) === 0);
    "#;
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(cx, script);
    });
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn delayed_double_canonicalization() {
    // Loop-carried doubles keep integral results in double encoding
    // until an escape point. -0 sign, NaN propagation, and integral
    // doubles escaping to Map/Set keys, properties, array indices
    // and string conversion must all observe canonical values.
    // Stats mode disables the delay, so run without it.
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(
            cx,
            r#"
            function check(cond, msg) { if (!cond) throw Error(msg); }
            function integralEscape(n) {
                let x = 0.5, s = 0;
                for (let i = 0; i < n; i++) { x = x + 0.5; s += x; }
                return [x, s];
            }
            let r = integralEscape(100000);
            check(r[0] === 50000.5, "x " + r[0]);
            check(Number.isInteger(r[1]), "s integer");
            function negZero(n) {
                let x = -0.5;
                for (let i = 0; i < n; i++) { x = x * 2 + 1; if (x > 0) x = -0.5; }
                return [x + 0.5, 1 / (x * 0), Object.is(x * 0, -0)];
            }
            r = negZero(100000);
            check(Object.is(r[0], 0) && !Object.is(r[0], -0), "y +0");
            check(r[1] === -Infinity && r[2] === true, "-0 sign");
            function nanLoop(n) {
                let x = 1.5, s = 0;
                for (let i = 0; i < n; i++) { x = x * 2 + 0.5; s += x; if (x > 1e308) x = 1.5; }
                let y = (1 / 0) - (1 / 0) + 1.5;
                for (let i = 0; i < 1000; i++) y = y * 2 + 1;
                return [s > 0, y, Number.isNaN(y)];
            }
            r = nanLoop(100000);
            check(r[0] && Number.isNaN(r[1]) && r[2], "nan");
            function nanCompare(n) {
                let x = 0 / 0, c = 0;
                for (let i = 0; i < n; i++) {
                    x = x + 1.5;
                    if (x > 0) c++;
                    if (x < 0) c += 10;
                    if (x >= 0) c += 100;
                }
                return c;
            }
            check(nanCompare(100000) === 0, "nanCompare");
            function escapeKeys(n) {
                let x = 0.5;
                for (let i = 0; i < n; i++) x = x + 0.5;
                const m = new Map();
                m.set(x, "hit");
                const set = new Set();
                set.add(x);
                const o = {};
                o[x] = 7;
                const a = [];
                a[x % 100] = 9;
                return [x, m.get(50000), set.has(50000), o["50000"], a[0], String(x)];
            }
            r = escapeKeys(99999);
            check(r[0] === 50000 && r[1] === "hit" && r[2] && r[3] === 7
                && r[4] === 9 && r[5] === "50000", "escapeKeys " + r);
            function storeInLoop(n) {
                const o = { v: 0 };
                let x = 0.5;
                for (let i = 0; i < n; i++) { x = x + 0.5; o.v = x; }
                return o.v;
            }
            check(storeInLoop(100000) === 50000.5, "storeInLoop");
            function callInLoop(n) {
                let x = 0.5, s = 0;
                const f = (v) => v + 1;
                for (let i = 0; i < n; i++) { x = x + 0.5; s += f(x); }
                return s;
            }
            check(callInLoop(1000) === 251750, "callInLoop");
            function stringAcc(n) {
                let x = "a";
                for (let i = 0; i < n; i++) x = x + "b";
                return x.length;
            }
            check(stringAcc(1000) === 1001, "stringAcc");
            function divLoop(n) {
                let x = 100000.5;
                for (let i = 0; i < n; i++) x = x / 2 + 0.25;
                return x;
            }
            check(Math.abs(divLoop(100000) - 0.5) < 1e-9, "divLoop");
            function incDouble(n) {
                let x = 0.5;
                for (let i = 0; i < n; i++) { x++; x--; x += 0.5; }
                return x;
            }
            check(incDouble(100000) === 50000.5, "incDouble");
            function doubleMath(n) {
                let x = 1.5, s = 0;
                for (let i = 0; i < n; i++) {
                    x = x * 1.0000001 + 0.5;
                    if (x > 1000) x -= 999;
                    s += x;
                }
                return s;
            }
            check(Math.abs(doubleMath(300000) - 150022539.15989292) < 0.01,
                "doubleMath " + doubleMath(300000));
            "#,
        );
    });
}

#[test]
fn numeric_miss_resumes_after_non_numeric_operands() {
    // String concat and other non-numeric operands of numeric
    // binary ops execute via the effectful helper and resume
    // natively instead of guard-exiting the segment every
    // iteration. Stats mode keeps the guard exit, so run
    // without it. Mixed numeric/string results, valueOf/toString
    // coercion and its exceptions, BigInt, and string relational
    // compares must all match interpreter semantics.
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(
            cx,
            r#"
            function check(cond, msg) { if (!cond) throw Error(msg); }
            function keyLoop(n) {
                const handlers = {};
                let out = 0;
                for (let k = 0; k < n; k++) {
                    let total = 0;
                    for (let i = 0; i < 20; i++) {
                        const factor = i + 1;
                        handlers["ev" + i] = (x) => { total += x * factor; return total; };
                    }
                    for (let i = 0; i < 200; i++) {
                        out += handlers["ev" + (i % 20)](i % 5) % 89;
                    }
                }
                return out;
            }
            check(keyLoop(200) === 1740000, "keyLoop " + keyLoop(200));
            function mixed(n) {
                let s = 0, t = "";
                for (let i = 0; i < n; i++) {
                    s += i % 7;
                    t = "v" + (i % 10);
                    s += t.length;
                    s = s - "1";
                    s = s * "2";
                    s = s / "2";
                    s = s % 100000;
                }
                return s;
            }
            check(mixed(100000) > 0, "mixed");
            function coerce(n) {
                let calls = 0;
                const obj = { valueOf() { calls++; return 3; },
                              toString() { calls += 100; return "4"; } };
                let s = 0;
                for (let i = 0; i < n; i++) {
                    s += obj + 1;
                    s += obj - 1;
                    s += obj * 2;
                }
                return [s, calls];
            }
            let r = coerce(10000);
            check(r[0] === 120000 && r[1] === 30000, "coerce " + r);
            function throwing(n) {
                const obj = { valueOf() { throw Error("boom"); } };
                let caught = 0, s = 0;
                for (let i = 0; i < n; i++) {
                    try { s += obj + 1; } catch (e) {
                        if (e.message !== "boom") throw e;
                        caught++;
                    }
                    s += 1;
                }
                return [s, caught];
            }
            r = throwing(10000);
            check(r[0] === 10000 && r[1] === 10000, "throwing " + r);
            function bigintLoop(n) {
                let s = 0n;
                for (let i = 0; i < n; i++) s = s + 1n;
                return s;
            }
            check(bigintLoop(100000) === 100000n, "bigint");
            function stringCompare(n) {
                let c = 0;
                for (let i = 0; i < n; i++) {
                    const a = "k" + (i % 10), b = "k5";
                    if (a < b) c++;
                    if (a >= b) c += 10;
                    if (a > "k9") c += 100;
                    if (a <= "k0") c += 1000;
                }
                return c;
            }
            check(stringCompare(10000) === 1055000,
                "stringCompare " + stringCompare(10000));
            function expRem(n) {
                let s = 0;
                for (let i = 0; i < n; i++) {
                    s += ("3" ** 2) + (10 % "3") + (2 ** "3");
                }
                return s;
            }
            check(expRem(10000) === 180000, "expRem " + expRem(10000));
            "#,
        );
    });
}

#[test]
fn dynamic_string_key_get_set() {
    // Dynamic string-key Get/SetProperty: content-keyed own-property
    // cache in the helpers plus effectful-resume on get miss.
    // Getter/setter, proto, symbol/numeric keys, coercion and its
    // exceptions, frozen/read-only, and shape changes must all
    // match interpreter semantics.
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(
            cx,
            r#"
            function check(cond, msg) { if (!cond) throw Error(msg); }
            function loop(n) {
                const o = {};
                let s = 0;
                for (let k = 0; k < n; k++) {
                    o["ev" + (k % 20)] = k;
                    s += o["ev" + (k % 20)];
                }
                o.extra = 7;
                check(o["extra"] === 7, "shape change");
                return s;
            }
            check(loop(50000) === 1249975000, "loop " + loop(50000));
            const proto = {};
            Object.defineProperty(proto, "g", { get() { return 42; } });
            const c = Object.create(proto);
            c.a = 1;
            let backing = 0;
            const d = {};
            Object.defineProperty(d, "p", {
                get() { return backing; },
                set(v) { backing = v; },
            });
            const p2 = { x: 1 };
            const c2 = Object.create(p2);
            for (let k = 0; k < 10000; k++) {
                check(c["g"] === 42, "proto getter");
                check(c["a"] === 1, "own");
                d["p"] = k;
                check(d["p"] === k, "accessor");
                check(c2["x"] === (k === 0 ? 1 : 2), "proto data/shadow");
                if (k === 0) c2["x"] = 2;
            }
            check(backing === 9999 && p2.x === 1, "setter/proto");
            const sym = Symbol("s");
            const e = {};
            e[sym] = 5;
            e[3] = "three";
            let calls = 0;
            const keyObj = { toString() { calls++; return "a"; } };
            const f = { a: 9 };
            const bad = { toString() { throw Error("boom"); } };
            let threw = 0;
            for (let k = 0; k < 10000; k++) {
                check(e[sym] === 5, "symbol");
                check(e[3] === "three" && e["3"] === "three", "numeric");
                check(f[keyObj] === 9, "coerce");
                try { f[bad]; } catch (err) { threw++; }
            }
            check(calls === 10000 && threw === 10000, "coerce counts");
            const g = {};
            Object.defineProperty(g, "ro", { value: 1, writable: false });
            const h = Object.freeze({ y: 3 });
            const arr = [10, 20, 30];
            for (let k = 0; k < 10000; k++) {
                g["ro"] = 2;
                check(g["ro"] === 1, "readonly");
                h["y"] = 4;
                h["z"] = 5;
                check(h["y"] === 3 && h["z"] === undefined, "frozen");
                check(arr["1"] === 20 && arr["length"] === 3, "array");
                check(f["nope" + (k % 3)] === undefined, "absent");
            }
            arr["1"] = 99;
            check(arr[1] === 99, "array str set");
            "#,
        );
    });
}

#[test]
fn dynamic_string_key_transition_store() {
    // Transition store via the content-key cache: fresh objects
    // repeatedly gaining the same dynamic properties (inline and
    // external locations), proto setter/accessor and non-writable
    // proto data must not be shadowed, frozen/sealed receivers
    // must not gain properties, wide objects crossing into map
    // mode and divergent shapes must stay correct.
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(
            cx,
            r#"
            function check(cond, msg) { if (!cond) throw Error(msg); }
            function build(n, width) {
                let out = 0;
                for (let k = 0; k < n; k++) {
                    const o = {};
                    for (let i = 0; i < width; i++) o["ev" + i] = i + k;
                    out += o.ev0 + o["ev" + (width - 1)];
                    check(Object.keys(o).length === width, "keys " + width);
                }
                return out;
            }
            check(build(20000, 20) === 20000 * 19 + 20000 * 19999, "build20");
            check(build(5000, 60) === 5000 * 59 + 5000 * 4999, "build60");
            // Proto setter: transition must not shadow it.
            let backing = 0;
            const proto = {};
            Object.defineProperty(proto, "s", { set(v) { backing = v; } });
            Object.defineProperty(proto, "ro", { value: 1, writable: false });
            proto.w = 10;
            for (let k = 0; k < 10000; k++) {
                const c = Object.create(proto);
                c["s"] = k;
                c["ro"] = 2;
                c["w"] = 20;
                check(!Object.hasOwn(c, "s") && !Object.hasOwn(c, "ro"), "no shadow");
                check(c.w === 20 && proto.w === 10, "writable proto shadow");
            }
            check(backing === 9999, "setter called");
            // Adding a proto setter after transitions were cached
            // must invalidate the guard.
            const proto2 = {};
            for (let k = 0; k < 1000; k++) {
                const c = Object.create(proto2);
                c["dyn"] = 1;
                check(c.dyn === 1, "pre-setter");
            }
            let backing2 = 0;
            Object.defineProperty(proto2, "dyn", { set(v) { backing2 = v; } });
            for (let k = 0; k < 1000; k++) {
                const c = Object.create(proto2);
                c["dyn"] = k;
                check(!Object.hasOwn(c, "dyn"), "guard invalidated");
            }
            check(backing2 === 999, "late setter");
            // Frozen / sealed / non-extensible: no new properties.
            for (let k = 0; k < 10000; k++) {
                const f = Object.freeze({});
                f["a" + (k % 5)] = 1;
                check(Object.keys(f).length === 0, "frozen");
                const s = Object.seal({ x: 1 });
                s["b" + (k % 5)] = 2;
                s.x = 3;
                check(s.x === 3 && Object.keys(s).length === 1, "sealed");
                const ne = Object.preventExtensions({});
                ne["c"] = 4;
                check(ne.c === undefined, "non-extensible");
            }
            // Divergent shapes through the same site.
            let total = 0;
            for (let k = 0; k < 20000; k++) {
                const o = k % 2 === 0 ? {} : { pre: 1 };
                o["dyn"] = k;
                total += o.dyn + (o.pre || 0);
            }
            check(total === 20000 * 19999 / 2 + 10000, "divergent");
            "#,
        );
    });
}

#[test]
fn osr_reuses_function_body_after_a_guard_exit_without_profiling() {
    // A non-Smi input forces the first add back into the VM. The later loop
    // must warm its own OSR site in the already compiled function.
    // Stats mode keeps the numeric guard exit (non-stats mode now
    // resumes natively after the helper instead).
    let definition = r#"
        function first(x) {
            x += 1; x += 2; x += 3; x += 4;
            x += 5; x += 6; x += 7; x += 8;
            if (x > 36) {
                for (let i = 0; i < 320; i++) x += 3;
            }
            return x;
        }
    "#;
    let warm = "if (first(0) !== 36) throw Error('wrong prefix');".repeat(128);
    let loop_call = r#"
        let hits = 0;
        if (first({valueOf() { hits++; return 1; }}) !== 997 || hits !== 1)
            throw Error('wrong fallback or OSR');
    "#;
    run(&format!("{definition}{warm}{loop_call}"), false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, definition);
        eval_checked(cx, &warm);
        let first = cx.vm().jit_stats();
        assert_eq!(first.function_compilations, 1, "{first:?}");
        assert_eq!(first.osr_entries, 0, "{first:?}");
        eval_checked(cx, loop_call);
        let shared = cx.vm().jit_stats();
        assert!(
            shared.guard_exits > first.guard_exits && shared.shared_osr_entries > 0,
            "{shared:?}"
        );
        assert_eq!(shared.compilations, 1);
    });
}

#[test]
fn loopless_function_enters_from_vm_calls_and_survives_gc() {
    // Unroll the caller to exclude all OSR and native-to-JS handoffs.
    let definition = r#"
        function adjust(a, b) {
            let x = a + b;
            x += 1; x += 2; x += 3; x += 4;
            x += 5; x += 6; x += 7; x += 8;
            return x;
        }
    "#;
    let calls = "if (adjust(8, 9, 10) !== 53) throw Error('bad result');".repeat(128);
    run(&format!("{definition}{calls}"), false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, definition);
        eval_checked(cx, &calls);
        let warm = cx.vm().jit_stats();
        assert_eq!(warm.function_compilations, 1, "{warm:?}");
        assert_eq!(warm.osr_entries, 0, "{warm:?}");
        assert!(warm.function_entries > 0 && warm.native_entries == warm.function_entries);
        Heap::run_gc(cx, GcType::Normal);
        eval_checked(cx, "if (adjust(1, 2) !== 39) throw Error('after GC');");
        let cold = cx.vm().jit_stats();
        assert!(cold.gc_repairs > warm.gc_repairs);
        assert!(cold.gc_bodies_survived > warm.gc_bodies_survived, "{cold:?}");
        // No re-warmup: the very first call after GC enters native.
        assert_eq!(cold.function_entries, warm.function_entries + 1, "{cold:?}");
        eval_checked(cx, &calls);
        let again = cx.vm().jit_stats();
        assert!(again.function_entries > cold.function_entries);
        assert_eq!(again.function_compilations, 1, "{again:?}");
        assert_eq!(again.compilations, warm.compilations, "{again:?}");
    });
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::Own)),
        |mut cx| {
            eval_checked(cx, definition);
            eval_checked(cx, &calls);
            assert_eq!(cx.vm().jit_stats().native_entries, 0);
        },
    );
}

#[test]
fn gc_surviving_identity_keeps_plans_admission_and_bodies() {
    // Stats mode disables plan recording, so run without it and
    // read the always-maintained counters. Plan-bearing callers
    // are evicted on GC but their plans are repaired, so the next
    // entry recompiles with the plan expanded and no re-warmup.
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .serialized_heap(None)
            .expose_gc(true),
        |mut cx| {
            eval_checked(
                cx,
                r#"
                function inc(o) { o.x += 1; o.y += o.x; return o.y; }
                function runInc(n) {
                    const o = { x: 0, y: 0 };
                    let s = 0;
                    for (let i = 0; i < n; i++) s += inc(o) % 89;
                    return s;
                }
                function runMap(n) {
                    const a = [];
                    for (let i = 0; i < 100; i++) a.push(i);
                    let s = 0;
                    for (let r = 0; r < n; r++) s += a.map((v) => v * 2 + 1)[99];
                    return s;
                }
                globalThis.__run = () => runInc(4000) + runMap(40);
                "#,
            );
            eval_checked(cx, "globalThis.__want = __run();");
            let warm = cx.vm().jit_stats();
            assert!(warm.compilations > 0 && warm.native_entries > 0, "{warm:?}");
            for _ in 0..5 {
                eval_checked(cx, "gc.run(); if (__run() !== __want) throw Error('after GC');");
            }
            let after = cx.vm().jit_stats();
            assert!(after.gc_repairs >= 5, "{after:?}");
            assert!(after.gc_bodies_survived > 0, "{after:?}");
            assert!(after.gc_plans_repaired > 0, "no plan repaired: {after:?}");
            // Only plan-bearing callers recompile (once per GC at
            // most); planless bodies and admission survive, so
            // this stays far below the old clear-everything count.
            assert!(after.compilations <= warm.compilations + 5 * 4, "{warm:?} -> {after:?}");
            assert_eq!(after.cache_invalidations, 0, "{after:?}");
        },
    );
}

#[test]
fn native_call_enters_loopless_callee_and_returns_or_throws_once() {
    let script = r#"
        let effects = 0, caught = 0;
        const marker = {};
        const obj = {
            bias: 1,
            add(n) {
                let x = n + this.bias;
                x += 1; x += 2; x += 3; x += 4;
                x += 5; x += 6; x += 7; x += 8;
                effects++;
                if (n === 301) throw marker;
                return x;
            }
        };
        function caller(count) {
            let sum = 0;
            for (let i = 0; i < count; i++) {
                try {
                    sum += obj.add(i);
                    sum += 1; sum += 2; sum += 3; sum += 4;
                    sum += 5; sum += 6; sum += 7; sum += 8;
                } catch (e) {
                    if (e !== marker) throw e;
                    caught++;
                }
            }
            return sum;
        }
        if (caller(64) !== 6688 || effects !== 64 || caught !== 0) throw Error('warmup');
    "#;
    let throwing =
        "if (caller(400) !== 108626 || effects !== 464 || caught !== 1) throw Error('call/throw');";
    run(&format!("{script}{throwing}"), false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, script);
        // Work-weighted admission compiles the loopless method
        // within the warmup count; omitting native Call handoffs
        // would leave it below the entry threshold.
        assert!(
            cx.vm()
                .jit_exit_profiles()
                .iter()
                .any(|row| row.opcode == "CallWithReceiver" && row.reason == 9)
        );
        assert!(cx.vm().jit_stats().function_entries >= 1);
        eval_checked(cx, throwing);
        let stats = cx.vm().jit_stats();
        assert!(stats.osr_entries > 0 && stats.function_entries > 0, "{stats:?}");
        let returns = cx.vm().jit_backoff_stats();
        assert!(returns.return_jit_entries > 0, "{returns:?}");
        assert_eq!(
            stats.native_entries,
            stats.osr_entries
                + stats.function_entries
                + returns.return_vm_entries
                + returns.return_jit_entries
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
        assert!(calls.native_entries > 0, "{calls:?}");
        let exits = cx.vm().jit_exit_profiles();
        assert!(
            exits
                .iter()
                .any(|row| row.opcode == "Call" && row.reason == 9),
            "missing call frame handoff: {exits:?}"
        );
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
    for (case, expected_guard) in [
        (
            "let calls = 0; const x = { get valueOf() { calls++; return function() { calls++; return 2; }; } }; if (add(x) !== 32 || calls !== 2) throw Error('object');",
            true,
        ),
        (
            "let r = add('x'); if (r.length !== 31 || r[0] !== 'x') throw Error('string');",
            true,
        ),
        (
            "let caught = false; try { add(Symbol()); } catch (e) { caught = e instanceof TypeError; } if (!caught) throw Error('symbol');",
            true,
        ),
        ("if (add(-0) !== 30) throw Error('negative zero');", false),
        ("if (!Number.isNaN(add(NaN))) throw Error('NaN');", false),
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
        assert_eq!(
            stats.guard_exits > 0,
            expected_guard,
            "unexpected type guard for {case}: {stats:?}"
        );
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
fn gc_safepoints_keep_live_objects_and_repair_cache() {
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
    assert!(
        stats.gc_repairs > 0 && stats.gc_bodies_survived > 0,
        "no cache repair/survival: {stats:?}"
    );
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
            assert!(grown.gc_repairs > warm.gc_repairs, "no cache repair during grow: {grown:?}");
            assert!(
                final_stats.compilations == grown.compilations
                    && final_stats.native_instructions > grown.native_instructions,
                "body did not survive resize or no native execution: {grown:?} -> {final_stats:?}"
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
        stats.gc_repairs > 1 && stats.gc_bodies_survived > 0,
        "no cache repair/survival: {stats:?}"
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
                        assert!(after_jit.gc_repairs > before_jit.gc_repairs, "{after_jit:?}");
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
                        row.reason == 2 && row.completed_bytecodes == 8192 * row.exits
                    }),
                    "{exits:?}"
                );
                assert!(
                    exits.iter().any(|row| {
                        row.reason == 9 && row.opcode == "Ret" && row.completed_bytecodes > 0
                    }),
                    "caller Ret was not reported as a frame exit: {exits:?}"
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
                // Padding aligns the store with the last unit of an
                // 8192-bytecode activation (see the resume assertion).
                PADDING
                total += i;
                obj.value = i;
                // The budget of the store is not charged along with that of the instructions
                // after it, because this loop starts there.
                do { total += 0; } while (total < 0);
                total += 1; total -= 1; total += 1; total -= 1;
                total += 1; total -= 1; total += 1; total -= 1;
                total += 1; total -= 1; total += 1; total -= 1;
                total += 1; total -= 1; total += 1; total -= 1;
                total += 1; total -= 1; total += 1; total -= 1;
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
    // The length of the iteration is a power of two with one of these.
    let mut budget_exits = [0; 2];
    for padding in 0..16 {
        let script = script.replace("PADDING", &"total += 1; ".repeat(padding));
        let script = script.replace("1619100", &(1619100 + 1800 * padding).to_string());
        for combined in [false, true] {
            with_test_context(
                OptionsBuilder::new()
                    .jit(true)
                    .jit_stats(true)
                    .jit_set_named_property_resume(true)
                    .jit_set_named_property_combined(combined),
                |mut cx| {
                    eval_checked(cx, &script);
                    let backoff = cx.vm().jit_backoff_stats();
                    budget_exits[combined as usize] +=
                        backoff.set_named_property_resume_budget_exits;
                    for row in cx.vm().jit_exit_profiles() {
                        if row.reason == 6 && row.opcode == "SetNamedProperty" {
                            assert!(row.exit_pc > row.instruction_pc, "{row:?}");
                            assert_eq!(row.completed_bytecodes, 8192 * row.exits, "{row:?}");
                        }
                    }
                },
            );
        }
    }
    assert!(budget_exits.iter().all(|exits| *exits > 0), "{budget_exits:?}");

    let script = script.replace("PADDING", "");
    for (resume, combined) in [(false, false), (true, false), (true, true)] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_set_named_property_resume(resume)
                .jit_set_named_property_combined(combined),
            |mut cx| {
                eval_checked(cx, &script);
                let jit = cx.vm().jit_stats();
                let backoff = cx.vm().jit_backoff_stats();
                if resume {
                    assert!(backoff.set_named_property_resumes > 1000, "{backoff:?}");
                    assert!(jit.native_instructions > 9000, "{jit:?}");
                    // Every store in native code goes on in the loop, unless the
                    // budget is used up. The setter is compiled as well, and has
                    // entries of its own that may be suppressed.
                    assert_eq!(
                        backoff.set_named_property_resumes
                            + backoff.set_named_property_resume_budget_exits,
                        backoff.set_named_property_generic_calls,
                        "{backoff:?}"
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
                    assert!(cx.vm().jit_stats().gc_repairs > 0);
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
    // Pin the cache capacity in a child process (the default is
    // now thousands of bodies) and exceed it during one setter.
    const CHILD: &str = "BRIMSTONE_TEST_STORE_EVICTION_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rust::jit::named_store_resume_is_invalidated_by_nested_jit_cache_eviction",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("BRIMSTONE_JIT_CACHE_LIMIT", "256")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "eviction child failed: {stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "child test did not run: {stdout}\n{stderr}");
        return;
    }
    const WORKERS: u64 = 769;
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
    for index in 0..WORKERS {
        script.push_str(&format!(
            "function worker{index}() {{ let sum = 0; for (let i = 0; i < 256; i++) sum += i; return sum; }}\n"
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
    for index in 0..WORKERS {
        script.push_str(&format!(
            "            if (worker{index}() !== 32640) throw Error('nested loop {index}');\n"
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
                assert!(jit.compilations > WORKERS, "{jit:?}");
                assert!(jit.cache_evictions > 0, "{jit:?}");
                assert_eq!(jit.compilations - jit.cache_evictions, jit.cache_peak_entries as u64);
                assert_eq!(jit.cache_invalidations, 0, "{jit:?}");
                // The nested returns fill the bounded exit profile before the
                // setter exits. Account for every helper call with uncapped counters.
                assert_eq!(
                    backoff.set_named_property_generic_calls,
                    backoff.set_named_property_resumes + 1,
                    "{backoff:?}"
                );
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
fn immediate_masks_and_dense_reads_stitch_across_the_loop() {
    let script = r#"
        function scan(values, n) {
            let sum = 0;
            for (let i = 0; i < n; i++) sum += values[i & 3] & -257;
            return sum;
        }
        // After clearing bit 8 the four elements are 1, 2, -258 and 65539.
        if (scan([1, 258, -2, 65539], 4000) !== 65284000)
            throw Error('wrong dense slot or signed mask');

        function mask(value, n) {
            let result;
            for (let i = 0; i < n; i++) result = value & -65537;
            return result;
        }
        if (mask(-1, 1000) !== -65537) throw Error('extra-wide mask');
        let conversions = 0;
        const object = { valueOf() { conversions++; return 65539; } };
        if (mask(object, 100) !== 3 || conversions !== 100)
            throw Error('mask coercion was lost or repeated');
    "#;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::MethodSmiCompare)),
        |mut cx| {
            eval_checked(cx, script);
            let stats = cx.vm().jit_backoff_stats();
            assert!(stats.native_dense_index_hits > 0, "{stats:?}");
            assert!(stats.native_backedges > 0, "{stats:?}");
            assert!(cx.vm().jit_stats().budget_exits > 0);
            let exits = cx.vm().jit_exit_profiles();
            assert!(
                exits
                    .iter()
                    .any(|row| row.opcode == "BitAndImm" && row.reason == 1),
                "non-Smi operand did not reach the mask guard: {exits:?}"
            );
        },
    );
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
fn numeric_expansion_opcodes_match_interpreter_and_jit() {
    let script = r#"
        function ops(a, b) {
            return [+a, -a, ~a, a | b, a ^ b, a << b, a >> b, a >>> b,
                a | 3, a ^ 3, a << 3, a >> 3, a >>> 3];
        }
        const values = ops(-2147483648, 33);
        const expected = [ -2147483648, 2147483648, 2147483647,
            -2147483615, -2147483615, 0, -1073741824, 1073741824,
            -2147483645, -2147483645, 0, -268435456, 268435456 ];
        for (let i = 0; i < expected.length; i++)
            if (!Object.is(values[i], expected[i])) throw Error('numeric op ' + i + ': ' + values[i]);
        if (!Object.is(+(-0), -0) || !Object.is(ops(0, 1)[1], -0)) throw Error('signed zero');
        if ((-1 >>> 0) !== 4294967295 || (1 << -32) !== 1 || (-8 >> 33) !== -4 || (1 >>> -1) !== 0)
            throw Error('shift count/sign');

        let conversions = 0;
        const coercible = { [Symbol.toPrimitive]() { conversions++; return 4; } };
        function post(value) { return value++; }
        if (post(coercible) !== 4 || conversions !== 1) throw Error('postfix conversion once');
        const throwing = { [Symbol.toPrimitive]() { throw 73; } };
        let writes = 0;
        const holder = { get value() { return throwing; }, set value(v) { writes++; } };
        try { holder.value++; throw Error('expected conversion throw'); } catch (e) { if (e !== 73) throw e; }
        let stored = 9;
        try { stored = throwing++; throw Error('expected postfix throw'); } catch (e) { if (e !== 73) throw e; }
        if (stored !== 9 || writes !== 0) throw Error('write occurred after conversion throw');

        function makePostScope() {
            let x = 0;
            return function inner(n) { let total = 0; for (let i = 0; i < n; i++) total += x++; return total; };
        }
        const postScope = makePostScope();
        function bitOrLoop(n) { let x = 0; for (let i = 0; i < n; i++) x = x | 7; return x; }
        function shiftLoop(n) { let x = -1; for (let i = 0; i < n; i++) x = x >>> 1; return x; }
        if (postScope(1400) !== 979300 || bitOrLoop(1400) !== 7 || shiftLoop(1400) !== 0)
            throw Error('hot numeric loop');
    "#;
    run(script, false, false);
    brimstone_serialized_heap::init();
    let options = Rc::new(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .print_bytecode(true)
            .dump_buffer(Some(Mutex::new(String::new())))
            .build()
            .unwrap(),
    );
    let cx = ContextBuilder::new()
        .set_options(options.clone())
        .build()
        .unwrap();
    let source = Rc::new(
        Source::new_for_string("<numeric expansion>", Wtf8String::from_str(script)).unwrap(),
    );
    let (result, stats, backedges) = cx.execute_then_drop(|mut cx| {
        let result = cx
            .evaluate_script(source)
            .map_err(|e| e.format(cx, &FormatOptions::default()));
        (result, cx.vm().jit_stats(), cx.vm().jit_backoff_stats().native_backedges)
    });
    assert!(result.is_ok(), "numeric JIT fixture failed: {result:?}");
    assert!(stats.native_entries > 0 && stats.native_instructions > 0, "{stats:?}");
    assert!(backedges > 0, "numeric hot loops made no native progress");
    let dump = options.dump_buffer().unwrap().clone();
    for opcode in [
        "ToNumeric",
        "ToNumber",
        "Neg",
        "BitNot",
        "StoreToScope",
        "BitOr",
        "BitXor",
        "BitOrImm",
        "BitXorImm",
        "ShiftLeft",
        "ShiftRightArithmetic",
        "ShiftRightLogical",
        "ShiftLeftImm",
        "ShiftRightArithmeticImm",
        "ShiftRightLogicalImm",
    ] {
        assert!(
            dump.lines().any(|line| line
                .split_once(": ")
                .is_some_and(|(_, ins)| ins.split_whitespace().next() == Some(opcode))),
            "fixture did not generate {opcode}: {dump}"
        );
    }
    // Attribute native progress to each route rather than a different hot loop.
    for (opcode, expression, expected) in [
        ("ToNumber", "+value", "0"),
        ("Neg", "-value", "-0"),
        ("BitNot", "~value", "-1"),
        ("BitOr", "value | count", "33"),
        ("BitOrImm", "value | -65537", "-65537"),
        ("BitXor", "value ^ count", "33"),
        ("BitXorImm", "value ^ 7", "7"),
        ("ShiftLeft", "(value + 1) << count", "2"),
        ("ShiftLeftImm", "(value + 1) << -31", "2"),
        ("ShiftRightArithmetic", "(value - 8) >> count", "-4"),
        ("ShiftRightArithmeticImm", "(value - 8) >> 33", "-4"),
        ("ShiftRightLogical", "(value - 8) >>> count", "2147483644"),
        ("ShiftRightLogicalImm", "(value - 8) >>> -31", "2147483644"),
    ] {
        with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
            eval_checked(
                cx,
                &format!(
                    "function f(value, count) {{
                            let result;
                            for (let i = 0; i < 1400; i++) result = {expression};
                            return result;
                        }}
                        if (!Object.is(f(0, 33), {expected})) throw Error('{opcode}');"
                ),
            );
            assert!(
                cx.vm().jit_backoff_stats().native_backedges > 0,
                "{opcode} loop made no native progress"
            );
        });
    }
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(
            cx,
            r#"
                function make() {
                    // A captured let emits CheckTdz before ToNumeric in this loop.
                    var value = 0;
                    return function(n) {
                        let sum = 0;
                        for (let i = 0; i < n; i++) sum += value++;
                        return sum;
                    };
                }
                if (make()(1400) !== 979300) throw Error('scope');
            "#,
        );
        assert!(cx.vm().jit_backoff_stats().native_backedges > 0, "scope postfix");
        eval_checked(
            cx,
            r#"
                function post(input, n) {
                    let result;
                    for (let i = 0; i < n; i++) { let value = input; result = value++; }
                    return result;
                }
                if (post(4, 300) !== 4 || post(4n, 120) !== 4n ||
                    post(null, 120) !== 0 || post(true, 120) !== 1)
                    throw Error('postfix primitive types');
                let calls = 0;
                const object = { valueOf() { if (++calls === 8) throw 73; return 4; } };
                try { post(object, 120); throw Error('missing conversion exception'); }
                catch (e) { if (e !== 73) throw e; }
                if (calls !== 8) throw Error('conversion replay');
            "#,
        );
        // Short guard exits now cool the entry down, so the object
        // phase may run interpreted; the guard profile from the
        // earlier phases is the native evidence.
        assert!(
            cx.vm()
                .jit_exit_profiles()
                .iter()
                .any(|row| row.reason == 1 && row.instruction_pc == row.exit_pc)
        );
    });

    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::MethodSmiCompare)),
        |mut cx| {
            eval_checked(
                cx,
                r#"
                    function variable(n, input, count) {
                        let result;
                        for (let i = 0; i < n; i++) result = input >>> count;
                        return result;
                    }
                    function immediate(n, input) {
                        let result;
                        for (let i = 0; i < n; i++) result = input >>> 0;
                        return result;
                    }
                    function number(n, input, last) {
                        let result;
                        for (let i = 0; i < n; i++) result = +(i === 1399 ? last : input);
                        return result;
                    }
                    if (variable(1400, -1, 32) !== 4294967295 ||
                        immediate(1400, -1) !== 4294967295 ||
                        !Object.is(number(1400, -0, -0), -0)) throw Error('numeric fallback');
                    try { number(1400, 0, 1n); throw Error('expected BigInt TypeError'); }
                    catch (e) { if (!(e instanceof TypeError)) throw e; }
                "#,
            );
            let exits = cx.vm().jit_exit_profiles();
            // >>> stores the u32 result as a double inline now; only
            // ToNumber still guards (for the BigInt operand).
            for opcode in ["ShiftRightLogical", "ShiftRightLogicalImm"] {
                assert!(
                    !exits
                        .iter()
                        .any(|row| row.opcode == opcode && row.reason == 1),
                    "{opcode} guarded instead of storing its double result"
                );
            }
            assert!(
                exits.iter().any(|row| row.opcode == "ToNumber"
                    && row.reason == 1
                    && row.instruction_pc == row.exit_pc),
                "ToNumber did not guard before writing its destination"
            );
        },
    );
}

#[test]
fn default_jit_executes_multiply_loose_compare_and_log_not_loop() {
    let script = r#"
        function arithmetic(a, b, flag, n) {
            let total = 0;
            for (let i = 0; i < n; i++) {
                total += a * b;
                total += b * 3;
                if (a == b) total++;
                if (a != b) total += 2;
                if (!flag) total += 4;
            }
            return total;
        }
        if (arithmetic(7, 8, false, 1200) !== 103200)
            throw Error('register multiply / loose compare / not result');
        if (arithmetic(8, 8, true, 1200) !== 106800)
            throw Error('immediate multiply / equal SMI result');
    "#;
    run(script, false, false);

    brimstone_serialized_heap::init();
    let options = Rc::new(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .print_bytecode(true)
            .dump_buffer(Some(Mutex::new(String::new())))
            .build()
            .unwrap(),
    );
    let cx = ContextBuilder::new()
        .set_options(options.clone())
        .build()
        .unwrap();
    let source = Rc::new(
        Source::new_for_string("<default arithmetic JIT>", Wtf8String::from_str(script)).unwrap(),
    );
    let (result, stats, backoff) = cx.execute_then_drop(|mut cx| {
        let result = cx
            .evaluate_script(source)
            .map_err(|e| e.format(cx, &FormatOptions::default()));
        (result, cx.vm().jit_stats(), cx.vm().jit_backoff_stats())
    });
    assert!(result.is_ok(), "default JIT fixture failed: {result:?}");
    assert!(stats.native_entries > 0, "no native entry: {stats:?}");
    assert!(stats.native_instructions > 0, "no native instructions: {stats:?}");
    assert_eq!(stats.unsupported_exits, 0, "positive loop bailed out: {stats:?}");
    assert!(backoff.native_backedges > 0, "loop made no native progress: {backoff:?}");

    let dump = options.dump_buffer().unwrap().clone();
    for opcode in ["Mul", "MulImm", "LooseEqual", "LooseNotEqual", "LogNot"] {
        assert!(
            dump.lines().any(|line| {
                line.split_once(": ").is_some_and(|(_, instruction)| {
                    instruction.split_whitespace().next() == Some(opcode)
                })
            }),
            "fixture did not generate {opcode}: {dump}"
        );
    }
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
fn nonzero_argument_method_call_uses_general_frame_handoff() {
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
                    throw Error('nonzero-argument method call');
                "#,
            );
            let stats = cx.vm().jit_stats();
            let backoff = cx.vm().jit_backoff_stats();
            assert!(stats.native_instructions > 0, "{stats:?}");
            assert_eq!(backoff.method_call_completions, 0, "{backoff:?}");
            assert_eq!(
                backoff.method_call_unexecuted, 0,
                "nonzero-argc site entered the specialized helper: {backoff:?}"
            );
            let exits = cx.vm().jit_exit_profiles();
            assert!(
                exits
                    .iter()
                    .any(|row| row.opcode == "CallWithReceiver" && row.reason == 9),
                "missing method call frame handoff: {exits:?}"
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

#[test]
fn jit_call_family_hands_frames_to_vm_without_replaying_effects() {
    let script = r#"
            let effects = 0, throwCount = 0, proxyCount = 0;
            function add(a, b) { effects++; return a + b; }
            const receiver = { base: 4, add(value) { effects++; return this.base + value; } };
            function C(value) { effects++; this.value = value; }
            class A { constructor() { effects++; this.value = 6; } }
            class B extends A {}
            const thrown = {};
            function mayThrow(i) { throwCount++; if (i === 84) throw thrown; return i; }
            const proxy = new Proxy(function() {}, { apply(target, receiver, args) {
                proxyCount++;
                if (args[0] === 84) throw thrown;
            } });
            function plainCalls(n) { let sum = 0; for (let i = 0; i < n; i++) sum += add(i, 1); return sum; }
            function varargCalls(n) { let sum = 0; for (let i = 0; i < n; i++) sum += add(...[i, 2]); return sum; }
            function evalCalls(n) { for (let i = 0; i < n; i++) eval('effects++'); return n; }
            function evalVarargCalls(n) { for (let i = 0; i < n; i++) eval(...['effects++']); return n; }
            function constructCalls(n) { let last; for (let i = 0; i < n; i++) last = new C(i); return last.value; }
            function constructVarargCalls(n) { let last; for (let i = 0; i < n; i++) last = new C(...[i]); return last.value; }
            function finish(n) { let sum = 0; for (let i = 0; i < n; i++) sum += i; return sum; }
            function caughtCalls(target, n) {
                let caught = 0;
                for (let i = 0; i < n; i++) try { target(i); }
                catch (error) { if (error !== thrown) throw error; caught++; }
                return caught;
            }
            function caughtProxyCalls(target, n) {
                let caught = 0;
                for (let i = 0; i < n; i++) try { target(i); }
                catch (error) { if (error !== thrown) throw error; caught++; }
                return caught;
            }
            if (plainCalls(1200) !== 720600 || varargCalls(1200) !== 721800 ||
                evalCalls(1200) !== 1200 || evalVarargCalls(1200) !== 1200 ||
                constructCalls(1200) !== 1199 ||
                constructVarargCalls(1200) !== 1199 || finish(1200) !== 719400 ||
                [1200].map(finish)[0] !== 719400 || caughtCalls(mayThrow, 1200) !== 1 ||
                caughtProxyCalls(proxy, 1200) !== 1 || proxyCount !== 1200 ||
                receiver.add(5) !== 9 || new B().value !== 6 || effects !== 7202 ||
                throwCount !== 1200)
                throw Error('call family side effects/result');
            "#;
    run(script, false, false);
    let options = OptionsBuilder::new()
        .jit(true)
        .jit_stats(true)
        .jit_direct_gc_stress(true);
    with_test_context(options, |mut cx| {
        eval_checked(cx, script);
        let stats = cx.vm().jit_stats();
        assert!(stats.native_instructions > 0, "{stats:?}");
        let exits = cx.vm().jit_exit_profiles();
        assert!(
            exits.iter().any(|row| row.reason == 9
                && row.opcode == "Call"
                && row.exit_pc == row.instruction_pc),
            "call did not publish the callee frame at its origin PC: {exits:?}"
        );
        assert!(
            exits
                .iter()
                .any(|row| row.reason == 10 && row.opcode == "Ret"),
            "hot function Ret did not return to outer dispatch: {exits:?}"
        );
        assert!(
            exits
                .iter()
                .any(|row| row.reason == 9 && row.opcode == "Ret"),
            "hot function Ret did not hand execution to its VM caller: {exits:?}"
        );
        assert!(
            exits.iter().any(|row| row.reason == 7
                && row.opcode == "Call"
                && row.exit_pc > row.instruction_pc),
            "missing native proxy throw handoff: {exits:?}"
        );
        let opcodes = cx.vm().jit_opcode_stats().collect::<Vec<_>>();
        // Spread arguments run an iterator loop before reaching the call.
        assert!(
            opcodes
                .iter()
                .any(|(opcode, row)| *opcode == OpCode::Construct && row.effect_resumes > 0),
            "Construct did not complete through the nested VM dispatcher: {opcodes:?}"
        );
    });
}

#[test]
fn default_jit_reenters_osr_caller_after_interpreter_return() {
    let script = r#"
        let effects = 0, catches = 0;
        const marker = {};
        // Keep the return into caller in the VM even once check() gets hot.
        function small(value) {
            if (value < 0) throw marker;
            return check(value);
        }
        function check(value) {
            effects++;
            if (value === 84) throw marker;
            return value + 1;
        }
        function caller(n) {
            let sum = 0;
            for (let i = 0; i < n; i++) {
                try {
                    sum += small(i);
                    sum += 1; sum += 2; sum += 3; sum += 4;
                    sum += 5; sum += 6; sum += 7; sum += 8;
                } catch (error) {
                    if (error !== marker) throw error;
                    catches++;
                    sum += 85;
                    sum += 1; sum += 2; sum += 3; sum += 4;
                    sum += 5; sum += 6; sum += 7; sum += 8;
                }
            }
            return sum;
        }
        if (caller(1200) !== 763800 || effects !== 1200 || catches !== 1)
            throw Error('interpreter return reentry result/effects');
    "#;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, script);
        let backoff = cx.vm().jit_backoff_stats();
        assert!(backoff.return_vm_entries > 0, "{backoff:?}");
        assert_eq!(backoff.return_jit_entries, 0, "{backoff:?}");
        assert!(backoff.return_native_instructions > 0, "{backoff:?}");
        assert_eq!(backoff.return_short_exits, 0, "{backoff:?}");
        eval_checked(cx, "if (effects !== 1200 || catches !== 1) throw Error('effects replayed');");
        Heap::run_gc(cx, GcType::Normal);
        eval_checked(cx, "if (caller(1200) !== 763800) throw Error('post-GC return');");
        let after_gc = cx.vm().jit_backoff_stats();
        assert!(after_gc.return_vm_entries > backoff.return_vm_entries, "{after_gc:?}");
        eval_checked(cx, "if (effects !== 2400 || catches !== 2) throw Error('post-GC effects');");
    });
}

#[test]
fn vm_return_call_admission_is_scoped_and_recovers() {
    const CHILD: &str = "BRIMSTONE_TEST_RETURN_CALL_CHILD";
    if let Ok(mode) = std::env::var(CHILD) {
        let enabled = mode == "on";
        with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
            eval_checked(
                cx,
                r#"
                let effects = 0, catches = 0;
                const marker = {};
                function small(i) {
                    effects++;
                    if (i === 84) throw marker;
                    return i;
                }
                function next(i) { effects++; return i; }
                function caller(n) {
                    let sum = 0;
                    for (let i = 0; i < n; i++) {
                        try {
                            sum += small(i);
                            sum += 1; sum += 2; sum += 3; sum += 4;
                            sum += next(i);
                        } catch (e) {
                            if (e !== marker) throw e;
                            catches++;
                        }
                    }
                    return sum;
                }
                if (caller(1200) !== 1450622 || effects !== 2399 || catches !== 1)
                    throw Error('return call side effects');
            "#,
            );
            let before = cx.vm().jit_backoff_stats();
            assert!(before.return_vm_entries > 0, "{before:?}");
            assert!(before.call_frames > 0, "{before:?}");
            assert_eq!(
                before.call_frames,
                before.call_callee_absent
                    + before.call_callee_resident_entry
                    + before.call_callee_resident_ineligible
            );
            assert_eq!(
                before.call_frames,
                before.call_callee_ret
                    + before.call_callee_load_ret
                    + before.call_callee_get_named_ret
                    + before.call_callee_other_short_leaf
                    + before.call_callee_other
            );
            assert!(before.call_active_with_successor <= before.call_callee_active);
            assert!(before.call_callee_active <= before.call_callee_resident_entry);
            // Add, four LoadImmediate/Add pairs, LoadGlobal, Mov and Call.
            // This site's 12 bytecodes do not qualify for the shared <=8 rule.
            assert!(before.return_vm_call_completed_9_16 > 0, "{before:?}");
            assert_eq!(before.return_vm_call_completed_le_8, 0);
            println!("vm_return_entries={}", before.return_vm_entries);
            if enabled {
                assert!(before.return_vm_call_suppressed > 0, "{before:?}");
            } else {
                assert_eq!(before.return_vm_call_suppressed, 0, "{before:?}");
            }
            Heap::run_gc(cx, GcType::Normal);
            eval_checked(
                cx,
                r#"
                if (caller(1200) !== 1450622 || effects !== 4798 || catches !== 2)
                    throw Error('post-GC return call side effects');
            "#,
            );
            let after = cx.vm().jit_backoff_stats();
            assert!(after.return_vm_entries > before.return_vm_entries, "{after:?}");
            if enabled {
                assert!(after.return_vm_call_suppressed > before.return_vm_call_suppressed);
            }
        });
        return;
    }
    let run = |mode: &str, limit: &str| {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rust::jit::vm_return_call_admission_is_scoped_and_recovers",
                "--nocapture",
            ])
            .env(CHILD, mode)
            .env("BRIMSTONE_JIT_RETURN_CALL_LIMIT", limit)
            .env("BRIMSTONE_JIT_FUNCTION_CACHED_ONLY", "1")
            .env("BRIMSTONE_JIT_FUNCTION_THRESHOLD", "64")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{mode} subprocess failed: {stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "child test did not run: {stdout}\n{stderr}");
        stdout
            .split_once("vm_return_entries=")
            .unwrap()
            .1
            .lines()
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap()
    };
    let baseline = run("off", "0");
    let limited = run("on", "16");
    assert!(limited < baseline, "{limited} >= {baseline}");
}

#[test]
fn return_after_callee_gc_keeps_caller_warm() {
    let script = r#"
        let calls = 0;
        function step(i) {
            calls++;
            if (i === 100) gc.run();
            return i;
        }
        function loop(n) {
            let sum = 0;
            for (let i = 0; i < n; i++) {
                sum += step(i);
                sum += 1; sum += 2; sum += 3; sum += 4;
                sum += 5; sum += 6; sum += 7; sum += 8;
            }
            return sum;
        }
        if (loop(240) !== 37320 || calls !== 240) throw Error('return after GC');
    "#;
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .serialized_heap(None)
            .expose_gc(true),
        |mut cx| {
            eval_checked(cx, script);
            let stats = cx.vm().jit_stats();
            assert!(stats.gc_repairs > 0 && stats.compilations >= 2, "{stats:?}");
            // The caller body and its return continuation survive
            // the callee-triggered GC, so return entries continue
            // across it without a re-warmup gap.
            let returns = cx.vm().jit_backoff_stats();
            let hits = returns.return_vm_entries + returns.return_jit_entries;
            assert!(hits > 200, "{hits} return entries");
        },
    );
}

#[test]
fn default_jit_reenters_osr_caller_after_native_return() {
    let script = r#"
        let effects = 0;
        function nativeCallee(value) {
            let sum = 0;
            for (let i = 0; i < 80; i++) sum += (i & 1) + value;
            effects++;
            return sum;
        }
        function caller(n) {
            let sum = 0;
            for (let i = 0; i < n; i++) {
                sum += nativeCallee(i);
                sum += 1; sum += 2; sum += 3; sum += 4;
                sum += 5; sum += 6; sum += 7; sum += 8;
            }
            return sum;
        }
        if (caller(120) !== 580320 || effects !== 120)
            throw Error('native return reentry result/effects');
    "#;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, script);
        let backoff = cx.vm().jit_backoff_stats();
        assert!(backoff.return_jit_entries > 0, "{backoff:?}");
        assert!(backoff.return_native_instructions > 0, "{backoff:?}");
        assert_eq!(backoff.return_short_exits, 0, "{backoff:?}");
        eval_checked(cx, "if (effects !== 120) throw Error('effects replayed');");
    });
}

#[test]
fn return_reentry_requires_default_tier_and_long_suffix() {
    let long_suffix = r#"
        function small(value) { return value + 1; }
        function caller(n) {
            let sum = 0;
            for (let i = 0; i < n; i++) {
                sum += small(i);
                sum += 1; sum += 2; sum += 3; sum += 4;
                sum += 5; sum += 6; sum += 7; sum += 8;
            }
            return sum;
        }
        if (caller(1200) !== 763800) throw Error('explicit tier result');
    "#;
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::Own)),
        |mut cx| {
            eval_checked(cx, long_suffix);
            let backoff = cx.vm().jit_backoff_stats();
            assert_eq!(backoff.return_vm_entries, 0, "{backoff:?}");
            assert_eq!(backoff.return_jit_entries, 0, "{backoff:?}");
        },
    );

    let short_suffix = r#"
        function small(value) { return value + 1; }
        function caller(n) {
            let sum = 0;
            for (let i = 0; i < n; i++) sum += small(i);
            return sum;
        }
        if (caller(1200) !== 720600) throw Error('short suffix result');
    "#;
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, short_suffix);
        let backoff = cx.vm().jit_backoff_stats();
        assert!(cx.vm().jit_stats().native_entries > 0, "{:?}", cx.vm().jit_stats());
        assert_eq!(backoff.return_vm_entries, 0, "{backoff:?}");
        assert_eq!(backoff.return_jit_entries, 0, "{backoff:?}");
        assert_eq!(backoff.return_short_exits, 0, "{backoff:?}");
    });
}

#[test]
fn jit_exception_instructions_transfer_to_vm_once() {
    let script = r#"
        let cleanups = 0;
        const marker = {message: "identity"};
        function terminal(value) {
            let i = 0;
            while (i < 100) i++;
            throw value;
        }
        function finalize(value) {
            try { throw value; }
            finally {
                for (let i = 0; i < 100; i++) cleanups++;
            }
        }
        function constError() {
            const binding = 3;
            let i = 0;
            while (i < 100) i++;
            binding = 4;
        }
        class Base {}
        class Child extends Base {
            fail() {
                let i = 0;
                while (i < 100) i++;
                delete super.x;
            }
        }
        try { terminal(marker); throw Error("missing throw"); }
        catch (error) { if (error !== marker) throw error; }
        try { finalize(marker); throw Error("missing rethrow"); }
        catch (error) { if (error !== marker || cleanups !== 100) throw error; }
        try { constError(); throw Error("missing const error"); }
        catch (error) { if (!(error instanceof TypeError)) throw error; }
        try { new Child().fail(); throw Error("missing reference error"); }
        catch (error) { if (!(error instanceof ReferenceError)) throw error; }
    "#;
    run(script, false, false);

    let options = OptionsBuilder::new()
        .jit(true)
        .jit_stats(true)
        .jit_direct_gc_stress(true)
        .serialized_heap(None);
    with_test_context(options, |mut cx| {
        eval_checked(cx, script);
        let exits = cx.vm().jit_exit_profiles();
        for opcode in ["Throw", "Rethrow", "ErrorConst", "ThrowNewError"] {
            assert!(
                exits.iter().any(|row| row.opcode == opcode
                    && row.reason == 7
                    && row.exit_pc > row.instruction_pc),
                "{opcode} did not hand its exception to the VM at after-PC: {exits:?}"
            );
        }
        assert!(cx.vm().jit_stats().gc_safepoints >= 4);
    });
}

#[test]
fn number_add_sub_mul_continue_in_native_code() {
    for (opcode, body, a, b, expected) in [
        ("Add", "x = a + b", "1.5", "2", "3.5"),
        ("Sub", "x = a - b", "Infinity", "1", "Infinity"),
        ("Mul", "x = a * b", "1.5", "2", "3"),
        ("Add", "x = a + b", "-1.5", "0.5", "-1"),
        ("AddImm", "x = a + 1", "2147483647", "0", "2147483648"),
        ("SubImm", "x = a - 1", "Infinity", "0", "Infinity"),
        ("MulImm", "x = a * -2", "0", "0", "-0"),
    ] {
        let script = format!(
            r#"
            function f(a,b) {{ let x; for (let i=0;i<1400;i++) {{ {body}; }} return x; }}
            if (!Object.is(f({a},{b}), {expected})) throw Error('{opcode}');
        "#
        );
        run(&script, false, false);
        with_test_context(OptionsBuilder::new().jit(true), |cx| eval_checked(cx, &script));
        with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
            eval_checked(cx, &script);
            assert!(
                cx.vm().jit_backoff_stats().native_backedges > 100,
                "{opcode}: no native loop progress"
            );
            assert!(
                !cx.vm()
                    .jit_exit_profiles()
                    .iter()
                    .any(|row| row.opcode == opcode
                        && row.reason == 1
                        && row.instruction_pc == row.exit_pc),
                "{opcode} exited for Number operands: {:?}",
                cx.vm().jit_exit_profiles()
            );
        });
    }
    differential(
        r#"
        function loop(a,b,mode) {
            let x=a;
            for (let i=0;i<1400;i++) {
                if (mode === 0) x = x - b;
                else if (mode === 1) x = b - x;
                else x = x * b;
            }
            return x;
        }
        if (loop(Infinity,1,0) !== Infinity || loop(Infinity,1,1) !== Infinity ||
            !Number.isNaN(loop(NaN,2,2)) || !Object.is(loop(-0,1,2),-0))
            throw Error('aliased arithmetic');
        function values(a,b) {
            let x, y, z;
            for (let i=0;i<1400;i++) { x=a+b; y=a-b; z=a*b; }
            return [x,y,z];
        }
        let v=values(Infinity,Infinity);
        if (v[0] !== Infinity || !Number.isNaN(v[1]) || v[2] !== Infinity) throw Error('infinity');
        v=values(-0,-0);
        if (!Object.is(v[0],-0) || !Object.is(v[1],0) || !Object.is(v[2],0)) throw Error('zero');
    "#,
    );
}

#[test]
fn number_subtract_and_relational_comparisons_stay_native() {
    let script = r#"
        function f(units, other) {
            let lt, le, gt, ge;
            for (let i=0; i<1400; i++) {
                units -= 1;
                lt = units < other; le = units <= other;
                gt = units > other; ge = units >= other;
            }
            return [units, lt, le, gt, ge];
        }
        let v = f(Infinity, 0);
        if (v[0] !== Infinity || v[1] || v[2] || !v[3] || !v[4]) throw Error('infinity');
        v = f(NaN, 0);
        if (!Number.isNaN(v[0]) || v[1] || v[2] || v[3] || v[4]) throw Error('NaN');
        v = f(-Infinity, -Infinity);
        if (v[1] || !v[2] || v[3] || !v[4]) throw Error('negative infinity');
    "#;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true), |cx| eval_checked(cx, script));
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, script);
        assert!(cx.vm().jit_backoff_stats().native_backedges > 100);
        let exits = cx.vm().jit_exit_profiles();
        for opcode in [
            "SubImm",
            "LessThan",
            "LessThanOrEqual",
            "GreaterThan",
            "GreaterThanOrEqual",
        ] {
            assert!(
                !exits.iter().any(|row| row.opcode == opcode
                    && row.reason == 1
                    && row.instruction_pc == row.exit_pc),
                "{opcode} guard exit: {exits:?}"
            );
        }
    });
    differential(
        r#"
        let calls = 0;
        const value = { valueOf() { calls++; return 1; } };
        function f(a) { let x; for (let i=0;i<100;i++) x = a < 2; return x; }
        if (!f(value) || calls !== 100) throw Error('comparison coercion');
    "#,
    );
}

#[test]
fn expanded_number_arithmetic_and_truthiness_loops_match_interpreter() {
    let script = r#"
        function div(n, a, b) { let x; for (let i = 0; i < n; i++) x = a / b; return x; }
        function divImm(n, a) { let x; for (let i = 0; i < n; i++) x = a / -2; return x; }
        function rem(n, a, b) { let x; for (let i = 0; i < n; i++) x = a % b; return x; }
        function remImm(n, a) { let x; for (let i = 0; i < n; i++) x = a % -3; return x; }
        function exp(n, a, b) { let x; for (let i = 0; i < n; i++) x = a ** b; return x; }
        function truth(n, value, want) {
            let hits = 0;
            for (let i = 0; i < n; i++) if (value) hits++;
            return hits === (want ? n : 0);
        }
        if (!Object.is(div(1400, -0, 2), -0) || div(1400, 1, 0) !== Infinity ||
            !Object.is(divImm(1400, -0), 0) || !Object.is(divImm(1400, 0), -0)) throw Error('division');
        if (!Object.is(rem(1400, -0, 3), -0) || !Number.isNaN(rem(1400, 5, 0)) ||
            !Object.is(remImm(1400, -0), -0) || !Object.is(remImm(1400, 0), 0)) throw Error('remainder');
        if (exp(1400, -0, -3) !== -Infinity || exp(1400, 2, 3) !== 8) throw Error('exponent');
        if (!truth(1400, 'x', true) || !truth(1400, 0n, false) ||
            !truth(1400, 1n, true) || !truth(1400, NaN, false)) throw Error('truthiness');
        let conversions = 0;
        const numeric = { valueOf() { conversions++; return 8; } };
        if (div(40, 8, 2) !== 4 || div(120, numeric, 2) !== 4 || conversions !== 120)
            throw Error('numeric fallback effects');
    "#;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, script);
        assert!(
            cx.vm()
                .jit_exit_profiles()
                .iter()
                .any(|row| row.opcode == "Div"
                    && row.reason == 1
                    && row.instruction_pc == row.exit_pc)
        );
    });
    for (name, body) in [
        (
            "Div",
            "function f(n,a,b){let x;for(let i=0;i<n;i++)x=a/b;return x;} if(!Object.is(f(1400,-0,2),-0))throw Error('Div');",
        ),
        (
            "DivImm",
            "function f(n,a){let x;for(let i=0;i<n;i++)x=a/-2;return x;} if(!Object.is(f(1400,0),-0))throw Error('DivImm');",
        ),
        (
            "Rem",
            "function f(n,a,b){let x;for(let i=0;i<n;i++)x=a%b;return x;} if(!Object.is(f(1400,-0,3),-0))throw Error('Rem');",
        ),
        (
            "RemImm",
            "function f(n,a){let x;for(let i=0;i<n;i++)x=a%-3;return x;} if(!Object.is(f(1400,-0),-0))throw Error('RemImm');",
        ),
        (
            "Exp",
            "function f(n,a,b){let x;for(let i=0;i<n;i++)x=a**b;return x;} if(f(1400,-0,-3)!==-Infinity)throw Error('Exp');",
        ),
        (
            "TypeOf",
            "function f(n,v){let x;for(let i=0;i<n;i++)x=typeof v;return x;} if(f(1400,3)!=='number')throw Error('TypeOf');",
        ),
        (
            "JumpToBooleanTrue",
            "function f(n,v){let x=0;for(let i=0;i<n;i++)v || x++;return x;} if(f(1400,1n)!==0)throw Error('truthy');",
        ),
        (
            "JumpToBooleanFalse",
            "function f(n,v){let x=0;for(let i=0;i<n;i++)if(v)x++;return x;} if(f(1400,0n)!==0)throw Error('falsy');",
        ),
    ] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .jit_read_tier(Some(JitReadTier::MethodSmiCompare)),
            |mut cx| {
                eval_checked(cx, body);
                let stats = cx.vm().jit_stats();
                assert!(stats.native_instructions > 0, "{name}: {stats:?}");
                assert!(
                    cx.vm().jit_backoff_stats().native_backedges > 0,
                    "{name} made no native progress: {stats:?}"
                );
            },
        );
    }
}

#[test]
fn long_truthiness_branches_use_constant_targets_in_native_loops() {
    // The right-hand side exceeds the short forward offset in both cases.
    let rhs = std::iter::repeat_n("a", 40).collect::<Vec<_>>().join(" + ");
    for (operator, opcode, nonzero, zero) in [
        ("||", "JumpToBooleanTrueConstant", 3, 80),
        ("&&", "JumpToBooleanFalseConstant", 80, 0),
    ] {
        let script = format!(
            "function f(value, a) {{
                let result;
                for (let i = 0; i < 1400; i++) result = value {operator} ({rhs});
                return result;
            }}
            if (f(3, 2) !== {nonzero} || f(0, 2) !== {zero}) throw Error('{opcode}');"
        );
        let dump = Rc::new(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(true)
                .print_bytecode(true)
                .dump_buffer(Some(Mutex::new(String::new())))
                .build()
                .unwrap(),
        );
        brimstone_serialized_heap::init();
        let cx = ContextBuilder::new()
            .set_options(dump.clone())
            .build()
            .unwrap();
        cx.execute_then_drop(|mut cx| {
            eval_checked(cx, &script);
            assert!(cx.vm().jit_backoff_stats().native_backedges > 0, "{opcode}");
        });
        let instructions = dump.dump_buffer().unwrap();
        assert!(instructions.contains(&format!(": {opcode} ")), "{instructions}");
    }
}

#[test]
fn captured_tdz_and_truthiness_branches_reach_native_backedges() {
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::MethodSmiCompare)),
        |mut cx| {
            eval_checked(
                cx,
                r#"
                    function make() {
                        let x = 0;
                        return function(n) {
                            let s = 0;
                            for (let i = 0; i < n; i++) s += x++;
                            return s;
                        };
                    }
                    function failTdz() {
                        function inner() {
                            for (let i = 0; i < 1400; i++) if (i === 64 && shouldFail) return x;
                        }
                        let shouldFail = false;
                        inner();
                        shouldFail = true;
                        try { inner(); throw Error('missing TDZ'); }
                        catch (e) { if (!(e instanceof ReferenceError)) throw e; }
                        let x = 1;
                    }
                    function branch(n, value, expected) {
                        let hits = 0;
                        for (let i = 0; i < n; i++) if (value) hits++;
                        return hits === expected * n;
                    }
                    const postfix = make();
                    if (postfix(1400) !== 979300 || postfix(1400) !== 2939300 ||
                        failTdz() !== undefined || !branch(1400, {}, 1) ||
                        !branch(1400, '', 0) || !branch(1400, 0n, 0) ||
                        !branch(1400, 1n, 1)) throw Error('scope/truth branch');
                "#,
            );
            assert!(
                cx.vm().jit_backoff_stats().native_backedges > 0,
                "scope and truthiness loops made no native progress"
            );
            let profile = cx.vm().jit_exit_profiles().iter().find(|row| {
                row.opcode == "CheckTdz" && row.reason == 1 && row.instruction_pc == row.exit_pc
            });
            assert!(
                profile.is_some(),
                "hot TDZ did not exit at its original PC: {:?}",
                cx.vm().jit_exit_profiles()
            );
        },
    );
}

#[test]
fn effectful_for_in_helper_resumes_in_native_loop() {
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(
            cx,
            r#"
                    const source = { 2: true, b: true, 1: true, a: true };
                    for (let i = 0; i < 76; i++) source['k' + i] = i + 1;
                    function collectOwnKeys(object, keys, rounds) {
                        let count = 0;
                        for (let round = 0; round < rounds; round++) {
                            for (var key in object) keys[count++] = key;
                        }
                        return count;
                    }
                    const keys = [];
                    const firstKeys = ['1', '2', 'b', 'a'];
                    const count = collectOwnKeys(source, keys, 40);
                    if (count !== 3200 || keys.length !== count) throw Error('for-in cardinality');
                    for (let i = 0; i < count; i++) {
                        const index = i % 80;
                        if (keys[i] !== (index < 4 ? firstKeys[index] : 'k' + (index - 4)))
                            throw Error('for-in order');
                    }
                "#,
        );
        let stats = cx.vm().jit_opcode_stats().collect::<Vec<_>>();
        for wanted in [OpCode::NewForInIterator, OpCode::ForInNext] {
            assert!(
                stats
                    .iter()
                    .any(|(opcode, row)| *opcode == wanted && row.effect_resumes > 0),
                "{wanted:?} did not resume native execution: {stats:?}"
            );
        }
        assert!(cx.vm().jit_backoff_stats().native_backedges > 0);
    });
}

#[test]
fn sync_iterator_expansion_resumes_without_replaying_effects() {
    let script = r#"
        const thrown = {};
        const closeThrown = {};
        function makeSequence(count, throwNextAt, throwReturn = false) {
            const state = { next: 0, returns: 0 };
            const iterable = {
                [Symbol.iterator]() {
                    let next = 0;
                    return {
                        next() {
                            const index = next++;
                            state.next++;
                            if (index === throwNextAt) throw thrown;
                            return index < count ? { value: index, done: false } : { done: true };
                        },
                        return() {
                            state.returns++;
                            if (throwReturn) throw closeThrown;
                            return { done: true };
                        }
                    };
                }
            };
            return { state, iterable };
        }
        function drain(iterable, rounds) {
            let sum = 0;
            for (let round = 0; round < rounds; round++)
                for (const value of iterable) sum += value;
            return sum;
        }
        function stop(iterable, rounds) {
            for (let round = 0; round < rounds; round++) for (const value of iterable) break;
        }
        function failBody(iterable, rounds) {
            let caught = 0;
            for (let round = 0; round < rounds; round++) {
                try { for (const value of iterable) throw thrown; }
                catch (error) { if (error !== thrown) throw error; caught++; }
            }
            return caught;
        }
        function failBodyWithThrowingReturn(iterable) {
            try { for (const value of iterable) throw thrown; }
            catch (error) { if (error !== thrown) throw error; return error; }
        }
        function stopWithThrowingReturn(iterable, rounds) {
            let caught = 0;
            for (let round = 0; round < rounds; round++) {
                try { for (const value of iterable) break; }
                catch (error) { if (error !== closeThrown) throw error; caught++; }
            }
            return caught;
        }
        function drainThrowingNext(iterable, rounds) {
            let caught = 0;
            for (let round = 0; round < rounds; round++) {
                try { for (const value of iterable) { /* consume */ } }
                catch (error) { if (error !== thrown) throw error; caught++; }
            }
            return caught;
        }
        const normal = makeSequence(2, -1);
        if (drain(normal.iterable, 1200) !== 1200 || normal.state.next !== 3600 || normal.state.returns !== 0)
            throw Error('normal iterator counts');
        const broken = makeSequence(3, -1);
        stop(broken.iterable, 1200);
        if (broken.state.next !== 1200 || broken.state.returns !== 1200) throw Error('break iterator counts');
        const throwing = makeSequence(3, -1);
        if (failBody(throwing.iterable, 1200) !== 1200 || throwing.state.next !== 1200 || throwing.state.returns !== 1200)
            throw Error('throw iterator counts');
        const nextThrows = makeSequence(3, 0);
        if (drainThrowingNext(nextThrows.iterable, 1200) !== 1200 ||
            nextThrows.state.next !== 1200 || nextThrows.state.returns !== 0)
            throw Error('next throw iterator counts');
        const returnThrows = makeSequence(3, -1, true);
        if (failBodyWithThrowingReturn(returnThrows.iterable) !== thrown ||
            returnThrows.state.next !== 1 || returnThrows.state.returns !== 1)
            throw Error('throw completion did not win over return throw');
        const breakThenThrow = makeSequence(3, -1, true);
        if (stopWithThrowingReturn(breakThenThrow.iterable, 200) !== 200 ||
            breakThenThrow.state.next !== 200 || breakThenThrow.state.returns !== 200)
            throw Error('throwing return() replay/count');
    "#;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, script);
        let rows = cx.vm().jit_opcode_stats().collect::<Vec<_>>();
        // Synchronous for-of combines result unpacking into IteratorNext;
        // IteratorUnpackResult is generated by for-await and is unreachable here.
        for wanted in [
            OpCode::GetIterator,
            OpCode::IteratorNext,
            OpCode::IteratorClose,
        ] {
            assert!(
                rows.iter().any(|(opcode, row)| *opcode == wanted
                    && (row.effect_resumes > 0 || row.effect_completions > 0)),
                "{wanted:?} had no JIT effect evidence: {rows:?}"
            );
        }
        let exits = cx.vm().jit_exit_profiles();
        assert!(
            exits.iter().any(|row| row.opcode == "IteratorClose"
                && row.reason == 7
                && row.exit_pc > row.instruction_pc),
            "missing native IteratorClose throw handoff: {exits:?}"
        );
    });
}

#[test]
fn in_proxy_has_throw_is_not_replayed_in_native_loop() {
    let script = r#"
        const thrown = {};
        let hasCalls = 0, caught = 0;
        const target = {};
        const proxy = new Proxy(target, { has(_target, key) {
            hasCalls++;
            if (key === '84') throw thrown;
            return true;
        } });
        function probe() {
            for (let i = 0; i < 1200; i++) {
                try { if (!(String(i) in proxy)) throw Error('missing key'); }
                catch (error) { if (error !== thrown || i !== 84) throw error; caught++; }
            }
        }
        probe();
        if (hasCalls !== 1200 || caught !== 1) throw Error('Proxy.has replay/count');
    "#;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, script);
        let rows = cx.vm().jit_opcode_stats().collect::<Vec<_>>();
        assert!(
            rows.iter().any(|(opcode, row)| *opcode == OpCode::In
                && (row.effect_resumes > 0 || row.effect_completions > 0)),
            "In had no JIT effect evidence: {rows:?}"
        );
        let exits = cx.vm().jit_exit_profiles();
        assert!(
            exits.iter().any(|row| row.opcode == "In"
                && row.reason == 7
                && row.exit_pc > row.instruction_pc),
            "missing native Proxy.has throw handoff: {exits:?}"
        );
    });
}

#[test]
fn object_creation_and_property_store_helpers_resume_in_native_loops() {
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(
            cx,
            r#"
                    function makeRecords(rounds) {
                        let last;
                        for (let i = 0; i < rounds; i++) last = { value: i };
                        return last;
                    }
                    function storeProperty(target, rounds) {
                        for (let i = 0; i < rounds; i++) target[i] = i;
                        return target[rounds - 1];
                    }
                    let getterCount = 0, keyCount = 0;
                    const key = { [Symbol.toPrimitive]() { keyCount++; return 'dynamic'; } };
                    const source = { get copied() {
                        getterCount++;
                        if (keyCount !== getterCount) throw Error('spread order');
                        return getterCount;
                    } };
                    function spreadRecords(rounds) {
                        let record;
                        for (let i = 0; i < rounds; i++) record = { [key]: i, ...source };
                        return record;
                    }
                    const last = makeRecords(1600);
                    const target = {};
                    if (last.value !== 1599 || storeProperty(target, 1600) !== 1599 ||
                        target[1599] !== 1599) throw Error('creation/store result');
                    const spread = spreadRecords(1200);
                    if (getterCount !== 1200 || keyCount !== 1200 || spread.copied !== 1200 ||
                        spread.dynamic !== 1199) throw Error('spread result');
                "#,
        );
        let stats = cx.vm().jit_opcode_stats().collect::<Vec<_>>();
        // DefineNamedProperty now stores through the inline cache /
        // store helper instead of the effectful path.
        assert!(
            cx.vm().jit_backoff_stats().native_set_named_property_hits > 0,
            "DefineNamedProperty did not take the native store path"
        );
        for wanted in [
            OpCode::NewObject,
            OpCode::SetProperty,
            OpCode::DefineProperty,
            OpCode::CopyDataProperties,
        ] {
            assert!(
                stats
                    .iter()
                    .any(|(opcode, row)| *opcode == wanted && row.effect_resumes > 0),
                "{wanted:?} did not resume native execution: {stats:?}"
            );
        }
    });
}

#[test]
fn effectful_key_and_setter_are_not_replayed_after_gc_or_throw() {
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_direct_gc_stress(true)
            .serialized_heap(None)
            .expose_gc(true),
        |mut cx| {
            eval_checked(
                cx,
                r#"
                let conversions = 0, writes = 0, last = -1;
                let fail = false;
                const thrown = { message: "setter threw" };
                const key = { [Symbol.toPrimitive]() { conversions++; return "x"; } };
                const target = {
                    set x(value) {
                        writes++;
                        last = value;
                        if (writes === 84) gc.run();
                        if (fail && writes === 584) throw thrown;
                    }
                };
                function drive(object, property, n) {
                    for (let i = 0; i < n; i++) object[property] = i;
                    return n;
                }
                if (drive(target, key, 500) !== 500 || writes !== 500 || last !== 499 || conversions !== 500)
                    throw Error('write or key replay after GC');
                fail = true;
                try { drive(target, key, 500); throw Error('missing setter throw'); }
                catch (error) { if (error !== thrown || error.message !== 'setter threw') throw error; }
                if (writes !== 584 || last !== 83 || conversions !== 584)
                    throw Error('write or key replay after throw');
            "#,
            );
            assert!(
                cx.vm()
                    .jit_opcode_stats()
                    .any(|(opcode, row)| opcode == OpCode::SetProperty
                        && row.effect_completions > row.effect_resumes)
            );
            let exits = cx.vm().jit_exit_profiles();
            for reason in [6, 7] {
                assert!(
                    exits.iter().any(|row| row.opcode == "SetProperty"
                        && row.reason == reason
                        && row.exit_pc > row.instruction_pc),
                    "{exits:?}"
                );
            }
            assert!(cx.vm().jit_stats().gc_repairs > 0);
            assert_eq!(cx.vm().jit_backoff_stats().set_named_property_post_throw_gc, 0);
        },
    );
}

#[test]
fn global_and_with_scope_effects_resume_in_native_loops() {
    let script = r#"
        globalThis.jitEffectGlobal = 0;
        function writeGlobal(rounds) {
            for (let i = 0; i < rounds; i++) jitEffectGlobal = i + 1;
            return jitEffectGlobal;
        }

        let getterCalls = 0, setterCalls = 0, unresolvedChecks = 0;
        const scope = {
            value: 3,
            removable: 1,
            hidden: 1000,
            get observed() { getterCalls++; return this.value; },
            set observed(v) { setterCalls++; this.value = v; }
        };
        // An own unscopables entry makes `hidden` resolve outside the with
        // object; other names still exercise dynamic read/write/delete.
        scope[Symbol.unscopables] = { hidden: true };
        let hidden = 5;
        function withEffects(rounds) {
            let total = 0, deletes = 0;
            for (let i = 0; i < rounds; i++) {
                with (scope) {
                    total += observed;
                    observed = i;
                    if (delete removable) deletes++;
                    total += hidden;
                    if (typeof phase2Missing === 'undefined') unresolvedChecks++;
                }
            }
            return [total, deletes];
        }
        if (writeGlobal(1200) !== 1200 || jitEffectGlobal !== 1200)
            throw Error('global store result');
        const result = withEffects(1200);
        if (result[0] !== 1200 * 5 + 3 + (1198 * 1199 / 2) || result[1] !== 1200 ||
            getterCalls !== 1200 || setterCalls !== 1200 || scope.value !== 1199 ||
            unresolvedChecks !== 1200 || 'removable' in scope)
            throw Error('with dynamic effects');
        delete globalThis.jitEffectGlobal;
    "#;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, script);
        let rows = cx.vm().jit_opcode_stats().collect::<Vec<_>>();
        for wanted in [
            OpCode::StoreGlobal,
            OpCode::PushWithScope,
            OpCode::LoadDynamic,
            OpCode::LoadDynamicOrUnresolved,
            OpCode::StoreDynamic,
            OpCode::DeleteBinding,
        ] {
            assert!(
                rows.iter()
                    .any(|(opcode, row)| *opcode == wanted && row.effect_resumes > 0),
                "{wanted:?} did not resume native execution: {rows:?}"
            );
        }
    });
}

#[test]
fn captured_iteration_class_and_arguments_effects_match_interpreter() {
    let script = r#"
        function collect(rounds) {
            const readers = [];
            for (let i = 0; i < rounds; i++) {
                readers[i] = () => i;
            }
            return readers;
        }
        function makeClasses(rounds) {
            const values = [];
            for (let i = 0; i < rounds; i++) {
                class Local {
                    #value = i;
                    get #privateValue() { return this.#value; }
                    set #privateValue(next) { this.#value = next; }
                    get value() { return this.#privateValue; }
                    set value(next) { this.#privateValue = next; }
                    static get tag() { return i; }
                }
                values[i] = Local;
            }
            return values;
        }
        function sloppyAlias(a) {
            a = 41;
            return arguments[0];
        }
        function strictAlias(a) {
            'use strict';
            a = 42;
            return arguments[0];
        }
        function restValues(...values) { return values; }
        const readers = collect(1200);
        if (readers.length !== 1200 || readers[0]() !== 0 || readers[1199]() !== 1199)
            throw Error('per-iteration closure binding');
        const classes = makeClasses(1200);
        const first = new classes[0](), last = new classes[1199]();
        first.value = 7;
        if (classes[0] === classes[1] || classes[0].tag !== 0 || classes[1199].tag !== 1199 ||
            first.value !== 7 || last.value !== 1199)
            throw Error('class/accessor/private identity');
        if (sloppyAlias(1) !== 41 || strictAlias(1) !== 1)
            throw Error('mapped and unmapped arguments');
        const rest = restValues(2, 3, 4);
        if (rest.length !== 3 || rest[0] !== 2 || rest[2] !== 4)
            throw Error('rest parameters');
    "#;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(cx, script);
        let rows = cx.vm().jit_opcode_stats().collect::<Vec<_>>();
        // These are inside hot loops and therefore prove native helper
        // completion/resumption. arguments/rest creation is prologue-only and
        // is covered above by interpreter/JIT semantic parity.
        for wanted in [OpCode::NewClosure, OpCode::NewClass, OpCode::NewAccessor] {
            assert!(
                rows.iter()
                    .any(|(opcode, row)| *opcode == wanted && row.effect_resumes > 0),
                "{wanted:?} did not resume native execution: {rows:?}"
            );
        }
    });
}

#[test]
fn generator_and_async_yield_handoffs_match_interpreter() {
    let script = r#"
        let finallyCount = 0;
        function* values(n) {
            try {
                for (let i = 0; i < n; i++) {
                    const incoming = yield i;
                    if (incoming !== i + 10) throw Error('generator sent value');
                }
            } finally { finallyCount++; }
        }
        function advance(generator, n) {
            let step = generator.next();
            for (let i = 0; i < n; i++) {
                if (step.value !== i || step.done) throw Error('generator yield sequence');
                step = generator.next(i + 10);
            }
            return step;
        }
        const g = values(140);
        const completed = advance(g, 140);
        if (!completed.done || finallyCount !== 1 || g.next().done !== true || finallyCount !== 1)
            throw Error('generator next/finally');
        const throwing = values(1000);
        advance(throwing, 120);
        let thrown;
        try { throwing.throw('sentinel'); } catch (error) { thrown = error; }
        if (thrown !== 'sentinel' || finallyCount !== 2 || throwing.next().done !== true || finallyCount !== 2)
            throw Error('generator throw/finally');
        const returning = values(1000);
        advance(returning, 120);
        const returned = returning.return(9);
        if (returned.value !== 9 || !returned.done || finallyCount !== 3 ||
            returning.next().done !== true || finallyCount !== 3) throw Error('generator return/finally');

        let closeCount = 0;
        const iterable = {
            [Symbol.asyncIterator]() {
                let i = 0;
                return {
                    next() { return Promise.resolve({value: ++i, done: false}); },
                    return() { closeCount++; return Promise.resolve({done: true}); }
                };
            }
        };
        async function consume() {
            let count = 0;
            for await (const value of iterable) {
                count += value;
                if (count > 0) break;
            }
            return count;
        }
        async function loop(input, n) {
            let sum = 0;
            for (let i = 0; i < n; i++) sum += await input;
            return sum;
        }
        async function rejection() {
            try { await Promise.reject('reject-sentinel'); }
            catch (error) { return error; }
        }
        const ready = Promise.resolve(1);
        let asyncDone = false;
        async function exerciseAsync() {
            const value = await consume();
            if (value !== 1 || closeCount !== 1) throw Error('for-await close');
            const loopValue = await loop(ready, 96);
            if (loopValue !== 96) throw Error('async await result');
            const rejected = await rejection();
            if (rejected !== 'reject-sentinel') throw Error('async rejection');
            asyncDone = true;
        }
        exerciseAsync();
    "#;
    for jit in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(jit)
                .jit_stats(jit)
                .jit_set_named_property_resume(jit),
            |mut cx| {
                eval_checked(cx, script);
                // Promise jobs may span script evaluation, so check completion with a
                // follow-up evaluation in both interpreter and JIT contexts.
                eval_checked(
                    cx,
                    "if (!asyncDone || closeCount !== 1) throw Error('async completion');",
                );
                if !jit {
                    return;
                }
                let exits = cx.vm().jit_exit_profiles();
                assert!(
                    exits.iter().any(|row| {
                        row.opcode == "Yield"
                            && matches!(row.reason, 9 | 10)
                            && row.instruction_pc == row.exit_pc
                    }),
                    "generator Yield did not hand off: {exits:?}"
                );
                assert!(
                    exits.iter().any(|row| {
                        row.opcode == "Await"
                            && matches!(row.reason, 9 | 10)
                            && row.instruction_pc == row.exit_pc
                    }),
                    "async Await did not hand off: {exits:?}"
                );
                assert!(
                    cx.vm().jit_stats().native_entries > 0,
                    "hot generator/async loops never entered native code: {:?}",
                    cx.vm().jit_stats()
                );
            },
        );
    }
}

#[test]
fn async_await_constructor_getter_throw_is_handed_off_once() {
    let script = r#"
        const marker = {};
        const ready = Promise.resolve(1);
        let constructorGets = 0;
        let caught;
        let done = false;
        Object.defineProperty(ready, 'constructor', {
            get() {
                constructorGets++;
                if (constructorGets === 37) throw marker;
                return Promise;
            }
        });
        async function exercise() {
            let sum = 0;
            try {
                for (let i = 0; i < 100; i++) {
                    sum += i;
                    await ready;
                }
            } catch (error) {
                caught = error;
            }
            return sum;
        }
        exercise().then(() => { done = true; });
    "#;
    for jit in [false, true] {
        let mut options = OptionsBuilder::new()
            .jit(jit)
            .jit_stats(jit)
            .jit_set_named_property_resume(jit)
            .serialized_heap(None);
        if jit {
            options = options.jit_direct_gc_stress(true);
        }
        with_test_context(options, |mut cx| {
            eval_checked(cx, script);
            eval_checked(
                cx,
                "if (!done || caught !== marker || constructorGets !== 37) throw Error('constructor getter throw was replayed or lost');",
            );
            if !jit {
                return;
            }
            let exits = cx.vm().jit_exit_profiles();
            assert!(
                exits.iter().any(|row| {
                    row.opcode == "Await" && row.reason == 7 && row.exit_pc > row.instruction_pc
                }),
                "Await did not hand the constructor getter exception to the VM at after-PC: {exits:?}"
            );
        });
    }
}

#[test]
fn char_code_at_fast_path_and_fallbacks_match_interpreter() {
    let script = r#"
        const original = String.prototype.charCodeAt;
        function sumCodes(s) {
            let sum = 0;
            for (let i = 0; i < 3000; i++) {
                const index = i & 3;
                sum += s.charCodeAt(index);
            }
            return sum;
        }
        const sum = sumCodes('A\u00e9\ud83d\ude00');
        // A, e-acute, and the two UTF-16 surrogate code units.
        if (sum !== 750 * (65 + 233 + 55357 + 56832))
            throw Error('UTF-16 charCodeAt');

        let replacements = 0;
        for (let i = 0; i < 200; i++) {
            if (i === 100) String.prototype.charCodeAt = function(index) {
                replacements++;
                return 700 + index;
            };
            const value = 'AB'.charCodeAt(i & 1);
            if (value !== (i < 100 ? 65 + (i & 1) : 700 + (i & 1)))
                throw Error('replaced charCodeAt');
        }
        if (replacements !== 100) throw Error('replacement count');
        String.prototype.charCodeAt = original;

        let conversions = 0;
        const index = { valueOf() { conversions++; return 1; } };
        for (let i = 0; i < 200; i++) {
            if ('AB'.charCodeAt(index) !== 66 || !Number.isNaN('AB'.charCodeAt(4)))
                throw Error('conversion or out-of-range');
        }
        if (conversions !== 200) throw Error('conversion count');

        let gets = 0, calls = 0, caught = 0;
        const marker = {};
        Object.defineProperty(String.prototype, 'charCodeAt', {
            configurable: true,
            get() {
                gets++;
                if (gets === 150) throw marker;
                return function(index) { calls++; return 900 + index; };
            }
        });
        for (let i = 0; i < 200; i++) {
            try {
                if ('AB'.charCodeAt(1) !== 901) throw Error('getter result');
            } catch (e) {
                if (e !== marker) throw e;
                caught++;
            }
        }
        if (gets !== 200 || calls !== 199 || caught !== 1)
            throw Error('getter replay or exception');
        Object.defineProperty(String.prototype, 'charCodeAt', {
            configurable: true, writable: true, value: original
        });
    "#;
    for jit in [false, true] {
        with_test_context(OptionsBuilder::new().jit(jit).jit_stats(jit), |mut cx| {
            eval_checked(cx, script);
            if jit {
                let stats = cx.vm().jit_backoff_stats();
                assert!(stats.native_char_code_at_hits > 2000, "{stats:?}");
                assert!(stats.native_string_proto_hits > 2000, "{stats:?}");
            }
        });
    }
}

#[test]
fn char_code_at_fast_path_is_disabled_for_explicit_read_tier() {
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(true)
            .jit_read_tier(Some(JitReadTier::Own)),
        |mut cx| {
            eval_checked(
                cx,
                r#"
                let total = 0;
                for (let i = 0; i < 3000; i++) total += 'A'.charCodeAt(0);
                if (total !== 195000) throw Error('charCodeAt');
            "#,
            );
            assert!(cx.vm().jit_stats().native_entries > 0);
            assert_eq!(cx.vm().jit_backoff_stats().native_char_code_at_hits, 0);
        },
    );
}

#[test]
fn polymorphic_and_prototype_reads_preserve_cache_guards() {
    let setup = r#"
        const parent = {value: 3};
        const objects = [{value: 1}, {a: 0, value: 2}, Object.create(parent)];
        const array = [];
        Array.prototype.jitProbe = 7;
        function poly(n) {
            let sum = 0;
            for (let i = 0; i < n; i++) sum += objects[i % 3].value;
            return sum;
        }
        function proto(n) {
            let sum = 0;
            for (let i = 0; i < n; i++) sum += array.jitProbe;
            return sum;
        }
        function missing(n) {
            let count = 0;
            for (let i = 0; i < n; i++) if (array.jitAbsent === undefined) count++;
            return count;
        }
        if (poly(3000) !== 6000 || proto(3000) !== 21000 || missing(3000) !== 3000)
            throw Error('initial cached values');
    "#;
    let invalidate = r#"
        let reads = 0;
        Object.defineProperty(parent, 'value', {
            configurable: true, get() { reads++; return 4; }
        });
        if (poly(3000) !== 7000 || reads !== 1000) throw Error('stale PIC');
        Object.defineProperty(parent, 'value', {value: 3});
        if (poly(3000) !== 6000 || reads !== 1000) throw Error('restored PIC');
    "#;
    let changes = r#"
        objects[1].value = 20;
        Array.prototype.jitProbe = 11;
        Array.prototype.jitAbsent = 42;
        if (poly(3000) !== 24000 || proto(3000) !== 33000 || missing(3000) !== 0)
            throw Error('changed cached values');
        delete Array.prototype.jitAbsent;
        if (missing(3000) !== 3000) throw Error('deleted prototype value');

        let gets = 0, caught = 0;
        const marker = {};
        Object.defineProperty(Array.prototype, 'jitProbe', {
            configurable: true,
            get() { if (++gets === 150) throw marker; return 13; }
        });
        for (let i = 0; i < 200; i++) {
            try {
                if (proto(1) !== 13) throw Error('getter result');
            } catch (e) {
                if (e !== marker) throw e;
                caught++;
            }
        }
        if (gets !== 200 || caught !== 1) throw Error('getter replay or exception');
        delete Array.prototype.jitProbe;
    "#;
    for (jit, tier) in [(false, None), (true, None), (true, Some(JitReadTier::Own))] {
        with_test_context(
            OptionsBuilder::new()
                .jit(jit)
                .jit_stats(jit)
                .jit_read_tier(tier),
            |mut cx| {
                eval_checked(cx, setup);
                if jit && tier.is_none() {
                    let stats = cx.vm().jit_backoff_stats();
                    assert!(stats.native_polymorphic_read_hits > 0, "{stats:?}");
                    assert!(stats.native_proto_read_hits > 0, "{stats:?}");
                }
                eval_checked(cx, invalidate);
                Heap::run_gc(cx, GcType::Normal);
                eval_checked(cx, changes);
                if tier.is_some() {
                    let stats = cx.vm().jit_backoff_stats();
                    assert_eq!(stats.native_polymorphic_read_hits, 0);
                    assert_eq!(stats.native_proto_read_hits, 0);
                }
            },
        );
    }
}

#[test]
fn literal_string_regexp_replace_search_test() {
    // Literal-pattern String.prototype.replace/replaceAll/search and
    // RegExp.prototype.test take the builtin identity IC (bit 27)
    // plus helper path, building the result in one allocation.
    // lastIndex semantics (g/y), empty patterns, ASCII case folding,
    // $-substitutions, non-literal patterns, overrides, and
    // coercions must keep generic semantics via the miss path.
    let script = r##"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        function warm(f) { let r; for (let i = 0; i < 200; i++) r = f(); return r; }
        check("g", warm(() => "aOoO".replace(/O/g, "0")) === "a0o0");
        check("nog", warm(() => "aOoO".replace(/O/, "0")) === "a0oO");
        const re = /O/g; re.lastIndex = 2;
        check("g reset", warm(() => "aOoO".replace(re, "0")) === "a0o0" && re.lastIndex === 0);
        const re2 = /O/; re2.lastIndex = 3;
        check("nog kept", warm(() => "aOoO".replace(re2, "0")) === "a0oO" && re2.lastIndex === 3);
        const re3 = /O/y;
        check("sticky hit", warm(() => { re3.lastIndex = 1; return "aOoO".replace(re3, "0"); }) === "a0oO");
        check("sticky after", re3.lastIndex === 2);
        check("sticky miss", warm(() => { re3.lastIndex = 0; return "aOoO".replace(re3, "0"); }) === "aOoO");
        check("sticky miss after", re3.lastIndex === 0);
        check("gy", warm(() => "aaab".replace(/a/gy, "x")) === "xxxb");
        check("replaceAll gy", warm(() => "aaba".replaceAll(/a/gy, "x")) === "xxba");
        check("empty g", warm(() => "abc".replace(/(?:)/g, "-")) === "-a-b-c-");
        check("empty str all", warm(() => "abc".replaceAll("", "-")) === "-a-b-c-");
        check("empty u", warm(() => "a\u{1F600}b".replace(/(?:)/gu, "-")) === "-a-\u{1F600}-b-");
        check("empty nou", warm(() => "a\u{1F600}b".replace(/(?:)/g, "-")) === "-a-\uD83D-\uDE00-b-");
        check("ci", warm(() => "aOoO".replace(/o/gi, "0")) === "a000");
        check("ci kelvin u", warm(() => "\u212AkK".replace(/k/giu, "x")) === "xxx");
        check("ci kelvin nou", warm(() => "\u212AkK".replace(/k/gi, "x")) === "\u212Axx");
        check("dollar amp", warm(() => "aOa".replace(/O/g, "[$&]")) === "a[O]a");
        check("dollar dollar", warm(() => "aOa".replace(/O/g, "$$")) === "a$a");
        check("dollar backtick", warm(() => "aOa".replace(/O/, "$`")) === "aaa");
        check("nonliteral", warm(() => "a1b22c".replace(/\d+/g, "#")) === "a#b#c");
        check("escaped dot", warm(() => "a.b".replace(/\./g, "-")) === "a-b");
        check("two-byte", warm(() => "\u03b1\u03b2\u03b3\u03b1\u03b2".replace(/\u03b2/g, "B")) === "\u03b1B\u03b3\u03b1B");
        check("surrogate pat", warm(() => "x\u{1F600}y\u{1F600}".replace(/\u{1F600}/gu, "E")) === "xEyE");
        check("overlap", warm(() => "aaaa".replace(/aa/g, "b")) === "bb");
        check("str first", warm(() => "aOoO".replace("O", "0")) === "a0oO");
        check("str all", warm(() => "aOoO".replaceAll("O", "0")) === "a0o0");
        let threw = false;
        try { warm(() => "abc".replaceAll(/b/, "x")); } catch (e) { threw = e instanceof TypeError; }
        check("replaceAll nonglobal throws", threw);
        check("fn repl", warm(() => "aObO".replace(/O/g, () => "0")) === "a0b0");
        check("coerce receiver", warm(() => String.prototype.replace.call(12321, /2/g, "x")) === "1x3x1");
        check("coerce repl", warm(() => "aOa".replace(/O/g, 0)) === "a0a");
        check("search", warm(() => "abcOdef".search(/O/)) === 3);
        check("search miss", warm(() => "abc".search(/z/)) === -1);
        check("search sticky", warm(() => "abc".search(/b/y)) === -1);
        const re7 = /O/g; re7.lastIndex = 5;
        check("search lastIndex", warm(() => "abcOdef".search(re7)) === 3 && re7.lastIndex === 5);
        const re8 = /O/g;
        check("test g", warm(() => { re8.lastIndex = 0; return re8.test("aOoO"); }) === true);
        check("test g after", re8.lastIndex === 2);
        check("test g fail", (() => { re8.lastIndex = 4; return re8.test("aOoO"); })() === false);
        check("test g fail after", re8.lastIndex === 0);
        check("test ci", warm(() => /o/i.test("aOa")) === true);
        const re10 = /O/g; re10[Symbol.replace] = (s, r) => "OVERRIDDEN";
        check("own symbol replace", warm(() => "aOa".replace(re10, "0")) === "OVERRIDDEN");
        const origReplace = RegExp.prototype[Symbol.replace];
        RegExp.prototype[Symbol.replace] = function (s, r) { return "PROTO"; };
        check("proto symbol replace", warm(() => "aOa".replace(/O/g, "0")) === "PROTO");
        RegExp.prototype[Symbol.replace] = origReplace;
        check("proto restored", warm(() => "aOa".replace(/O/g, "0")) === "a0a");
        const re11 = /O/g; re11.exec = () => null;
        check("own exec", warm(() => "aOa".replace(re11, "0")) === "aOa");
        const flagsDesc = Object.getOwnPropertyDescriptor(RegExp.prototype, "flags");
        Object.defineProperty(RegExp.prototype, "flags", { get() { return ""; }, configurable: true });
        check("flags override", warm(() => "aOoO".replace(/O/g, "0")) === "a0oO");
        Object.defineProperty(RegExp.prototype, "flags", flagsDesc);
        check("flags restored", warm(() => "aOoO".replace(/O/g, "0")) === "a0o0");
        class MyRe extends RegExp {}
        check("subclass", warm(() => "aOa".replace(new MyRe("O", "g"), "0")) === "a0a");
        const re12 = /O/y;
        check("lastIndex string", warm(() => { re12.lastIndex = "1"; return "aOoO".replace(re12, "0"); }) === "a0oO");
        check("concat recv", warm(() => ("aO" + "bO").replace(/O/g, "0")) === "a0b0");
        check("large", warm(() => "ab".repeat(5000).replace(/b/g, "B").length) === 10000);
    "##;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn split_join_builtin_inline_cache() {
    // String.prototype.split with a primitive separator and
    // Array.prototype.join over a fast dense array of primitives
    // take the builtin identity IC (bit 28) plus helper path:
    // split scans flat text into pre-sized dense storage, join
    // builds one allocation. Empty separator, limit coercion,
    // unicode, holes, object elements, @@split, overrides, and
    // subclass/array-like receivers must keep generic semantics
    // via the miss path. Loops are direct so the call sites sit
    // in OSR segments (short leaf wrappers are not compiled).
    let script = r##"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        function eq(actual, expected, name) {
            check(name, JSON.stringify(actual) === JSON.stringify(expected));
        }
        function warmSplit(text, sep) {
            let r; for (let i = 0; i < 200; i++) r = text.split(sep); return r;
        }
        function warmSplitLimit(text, sep, limit) {
            let r; for (let i = 0; i < 200; i++) r = text.split(sep, limit); return r;
        }
        function warmJoin(arr, sep) {
            let r; for (let i = 0; i < 200; i++) r = arr.join(sep); return r;
        }
        eq(warmSplit("a b c", " "), ["a", "b", "c"], "basic");
        eq(warmSplit("a b c", undefined), ["a b c"], "undef sep");
        eq(warmSplit("abc", ""), ["a", "b", "c"], "empty sep");
        eq(warmSplit("", ""), [], "empty both");
        eq(warmSplit("", "x"), [""], "empty text");
        eq(warmSplit("XXaXX", "XX"), ["", "a", ""], "edges");
        eq(warmSplit("aaaa", "aa"), ["", "", ""], "overlap");
        eq(warmSplitLimit("a b c d", " ", 2), ["a", "b"], "limit 2");
        eq(warmSplitLimit("a b c", " ", 0), [], "limit 0");
        eq(warmSplitLimit("a b c", " ", 1), ["a"], "limit 1");
        eq(warmSplitLimit("a b c", " ", -1), ["a", "b", "c"], "limit neg");
        eq(warmSplitLimit("a b c", " ", 2.9), ["a", "b"], "limit frac");
        eq(warmSplitLimit("a b c", " ", NaN), [], "limit nan");
        eq(warmSplitLimit("a b c", " ", "2"), ["a", "b"], "limit string");
        eq(warmSplit("a1b2c", 1), ["a", "b2c"], "sep number");
        eq(warmSplit("a,b", /,/), ["a", "b"], "sep regexp");
        eq(warmSplit("a1b2c", /(\d)/), ["a", "1", "b", "2", "c"], "sep capture");
        const sym = { [Symbol.split](s, lim) { return ["sym", s, lim]; } };
        eq(warmSplitLimit("hello", sym, 5), ["sym", "hello", 5], "sep symbol");
        eq(warmSplit("a\u{1F600}b\u{1F600}c", "\u{1F600}"), ["a", "b", "c"], "surrogate sep");
        eq(warmSplit("\u{1F600}x", ""),
           ["\uD83D", "\uDE00", "x"], "surrogate empty sep");
        eq(warmSplit("\u0100b\u0100c", "\u0100"), ["", "b", "c"], "two-byte");
        eq(warmSplit("abc", "\u0100"), ["abc"], "two-byte no match");
        eq(warmSplit("\u0100b\u0100c", "b"), ["\u0100", "\u0100c"], "two-byte text");
        eq(warmSplit("The quick " + "brown fox", " "),
           ["The", "quick", "brown", "fox"], "concat text");
        check("join basic", warmJoin(["a", "b", "c"], "-") === "a-b-c");
        check("join undef", warmJoin(["a", "b"], undefined) === "a,b");
        check("join empty", warmJoin([], "-") === "");
        check("join single", warmJoin(["only"], "-") === "only");
        check("join nums",
              warmJoin([1, 2.5, -0, 1e21, NaN, Infinity], ",")
                  === "1,2.5,0,1e+21,NaN,Infinity");
        check("join prims",
              warmJoin([true, false, null, undefined], "|") === "true|false||");
        check("join hole", warmJoin([1, , 3], "-") === "1--3");
        check("join obj",
              warmJoin([{ toString() { return "OBJ"; } }, "x"], "-") === "OBJ-x");
        check("join bigint", warmJoin([10n, 20n], "-") === "10-20");
        let threw = false;
        try { warmJoin([Symbol("s")], "-"); }
        catch (e) { threw = e instanceof TypeError; }
        check("join symbol throws", threw);
        check("join sep number", warmJoin(["a", "b"], 5) === "a5b");
        check("join two-byte", warmJoin(["a", "b"], "\u0100") === "a\u0100b");
        class MyArr extends Array {}
        check("join subclass", warmJoin(MyArr.from(["x", "y"]), "-") === "x-y");
        check("join frozen", warmJoin(Object.freeze(["f", "g"]), "-") === "f-g");
        check("join concat elem", warmJoin(["ab" + "cd", "ef"], "-") === "abcd-ef");
        // Overrides after the IC is filled: identity guard misses.
        const origSplit = String.prototype.split;
        String.prototype.split = function () { return ["overridden"]; };
        eq(warmSplit("a b", " "), ["overridden"], "split override");
        String.prototype.split = origSplit;
        eq(warmSplit("a b", " "), ["a", "b"], "split restored");
        const origJoin = Array.prototype.join;
        Array.prototype.join = function () { return "joined!"; };
        check("join override", warmJoin(["a"], "-") === "joined!");
        Array.prototype.join = origJoin;
        check("join restored", warmJoin(["a"], "-") === "a");
        // Polymorphic call sites.
        function polySplit(s, sep) {
            let r; for (let i = 0; i < 200; i++) r = s.split(sep); return r;
        }
        eq(polySplit("a b", " "), ["a", "b"], "poly split 1");
        eq(polySplit("a,b,c", ","), ["a", "b", "c"], "poly split 2");
        function polyJoin(a, sep) {
            let r; for (let i = 0; i < 200; i++) r = a.join(sep); return r;
        }
        check("poly join 1", polyJoin(["a", "b"], "-") === "a-b");
        check("poly join 2", polyJoin([1, null, 3], ",") === "1,,3");
    "##;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn inline_plan_builtin_call_wrapper() {
    // Arrow-wrapper short leaves never compile as functions, so
    // the builtin identity ICs are unreachable inside them; the
    // InlinePlan BuiltinCall op expands the method call in the
    // hot caller / fusion callback instead. The helper
    // revalidates prototype method identity and receiver kind
    // per execution and misses before side effects, so
    // overrides after the plan matures, own properties,
    // subclasses, wrong receivers, getters, and polymorphic
    // wrapper sites keep generic semantics. Regexp literals
    // are not materialized (compiled pattern, fresh lastIndex).
    let script = r##"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        function eq(actual, expected, name) {
            check(name, JSON.stringify(actual) === JSON.stringify(expected));
        }
        const words = ["alpha", "beta", "gamma"];
        const joinW = w => words.join("-");
        const joinArg = a => a.join("-");
        const replaceW = s => s.replace(/O/g, "0");
        const splitW = s => s.split(" ");
        const key = "k42";
        const getW = m => m.get(key);
        const setW = m => m.set(key, 42);
        const hasW = c => c.has(key);
        const delW = c => c.delete(key);
        const addW = s => s.add(42);
        const pushW = a => a.push(1);
        const upperW = s => s.toUpperCase();
        const charW = s => s.charCodeAt(1);
        const testW = r => r.test("hello");
        function warm(fn, arg, n) {
            let r; for (let i = 0; i < (n || 2000); i++) r = fn(arg); return r;
        }
        eq(warm(joinW, words), "alpha-beta-gamma", "join scope");
        eq(warm(joinArg, ["a", "b"]), "a-b", "join arg");
        eq(warm(joinArg, [1, null, 3]), "1--3", "join prims");
        eq(warm(joinArg, [1, , 3]), "1--3", "join hole");
        eq(warm(replaceW, "FOO BOO"), "F00 B00", "replace compiled");
        eq(warm(splitW, "a b c"), ["a", "b", "c"], "split");
        const m = new Map([["k42", 7]]);
        eq(warm(getW, m), 7, "map get");
        eq(warm(setW, m).get("k42"), 42, "map set");
        eq(warm(hasW, m), true, "map has");
        const st = new Set(["k42", 42]);
        eq(warm(hasW, st), true, "set has");
        eq(warm(addW, st).size, 2, "set add existing");
        let delOk = true;
        for (let i = 0; i < 2000; i++) {
            m.set("k42", 1); if (!delW(m)) delOk = false;
        }
        check("map delete", delOk);
        eq(delW(m), false, "map delete again");
        let delSetOk = true;
        for (let i = 0; i < 2000; i++) {
            st.add("k42"); if (!delW(st)) delSetOk = false;
        }
        check("set delete", delSetOk);
        let pushed;
        for (let i = 0; i < 2000; i++) {
            const a = [1, 2, 3]; pushed = pushW(a);
            check("push contents", a.length === 4 && a[3] === 1);
        }
        eq(pushed, 4, "push");
        eq(warm(upperW, "hello"), "HELLO", "upper ordinary");
        eq(warm(charW, "hello"), 101, "charCodeAt");
        eq(warm(testW, /ell/), true, "test arg");
        // Fusion callbacks.
        let cbSum = 0;
        for (let i = 0; i < 2000; i++)
            cbSum += ["FOO", "BOO"].map(s => s.replace(/O/g, "0"))[0].length;
        eq(cbSum, 6000, "fusion replace");
        const mm = new Map([["k42", 5]]);
        let getSum = 0;
        for (let i = 0; i < 2000; i++)
            getSum += [mm, mm].map(x => x.get(key))[0];
        eq(getSum, 10000, "fusion map get");
        // Overrides after the plan matures.
        const origJoin = Array.prototype.join;
        Array.prototype.join = function () { return "joined!"; };
        eq(warm(joinArg, ["a", "b"], 50), "joined!", "join override");
        Array.prototype.join = origJoin;
        eq(warm(joinArg, ["a", "b"], 50), "a-b", "join restored");
        const origGet = Map.prototype.get;
        Map.prototype.get = function () { return "got!"; };
        eq(warm(getW, mm, 50), "got!", "map get override");
        Map.prototype.get = origGet;
        eq(warm(getW, mm, 50), 5, "map get restored");
        // Own property, subclass, wrong receiver, getter.
        const ownJoin = ["a", "b"]; ownJoin.join = () => "own!";
        eq(warm(joinArg, ownJoin, 50), "own!", "join own prop");
        class MyMap extends Map {}
        eq(warm(getW, new MyMap([["k42", 9]]), 50), 9, "map subclass");
        eq(warm(getW, { get(k) { return "fake:" + k; } }, 50),
           "fake:k42", "get fake receiver");
        let threw = null;
        try { warm(getW, 42, 50); } catch (e) { threw = e; }
        check("get wrong receiver", threw instanceof TypeError);
        const sentinel = new Error("sentinel");
        threw = null;
        try { warm(getW, { get() { throw sentinel; } }, 50); }
        catch (e) { threw = e; }
        check("exception identity", threw === sentinel);
        let getterCalls = 0;
        const getterObj = {};
        Object.defineProperty(getterObj, "get", {
            get() { getterCalls++; return () => "via getter"; }
        });
        eq(warm(getW, getterObj, 50), "via getter", "getter method");
        eq(getterCalls, 50, "getter once per call");
        // Polymorphic wrapper site.
        const polyA = a => a.join("-");
        const polyB = a => a.join("+");
        let polySum = "";
        for (let i = 0; i < 2000; i++)
            polySum = (i % 2 ? polyA : polyB)(["a", "b"]);
        eq(polySum, "a-b", "polymorphic wrapper");
        // Global test lastIndex via generic miss.
        const reG = /l/g;
        const results = [];
        for (let i = 0; i < 2000; i++) results.push(testW(reG));
        check("test global lastIndex",
              results[0] === true && results[1] === true
                  && results[2] === false);
    "##;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn inline_plan_multi_this_prop_deferred_store() {
    // Class methods touching several own properties of `this`
    // (Counter.inc / Point.move shapes) inline behind one entry
    // shape guard with a patched displacement per property.
    // Straight-line plans defer this-stores to Ret (snapshot
    // spill slots), so arithmetic/builtin misses re-execute the
    // whole call with the heap untouched; this-derived push
    // (this.history.push) is a BuiltinCall whose miss likewise
    // precedes any heap store. Prototype mutation, push
    // override, subclass, frozen receiver, coercion, and
    // exception identity keep generic semantics.
    let script = r##"
        "use strict";
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        class Counter {
            constructor(start) { this.value = start; this.history = []; }
            inc(d) { this.value += d; this.history.push(this.value); return this.value; }
        }
        class Point {
            constructor(x, y) { this.x = x; this.y = y; }
            dist2() { return this.x * this.x + this.y * this.y; }
            move(dx, dy) { this.x += dx; this.y += dy; return this; }
        }
        let s = 0;
        for (let k = 0; k < 3000; k++) {
            const c = new Counter(k), p = new Point(3, 4);
            for (let i = 0; i < 100; i++) { c.inc(i % 7); p.move(1, -1); }
            s += c.value + p.dist2() + c.history.length;
        }
        check("hot checksum", s === 65158500);
        // Non-numeric arg: miss must not double-apply the store.
        const c1 = new Counter(10);
        for (let i = 0; i < 200; i++) c1.inc(1);
        check("string arg", c1.inc("5") === "2105" && c1.value === "2105");
        check("history after string arg",
              c1.history.length === 201 && c1.history[200] === "2105");
        let calls = 0;
        const c2 = new Counter(0);
        for (let i = 0; i < 200; i++) c2.inc(1);
        check("valueOf once",
              c2.inc({ valueOf() { calls++; return 5; } }) === 205 && calls === 1);
        // Push override after the plan matures.
        const c3 = new Counter(0);
        for (let i = 0; i < 200; i++) c3.inc(2);
        let pushed = 0;
        c3.history.push = function (v) {
            pushed++; return Array.prototype.push.call(this, v * 10);
        };
        check("override push",
              c3.inc(1) === 401 && pushed === 1
              && c3.history[c3.history.length - 1] === 4010);
        delete c3.history.push;
        check("after delete override", c3.inc(1) === 402);
        // Prototype method mutation after the plan matures.
        const p1 = new Point(1, 2);
        for (let i = 0; i < 200; i++) p1.move(1, 1);
        const origMove = Point.prototype.move;
        Point.prototype.move = function (dx, dy) { this.x += dx * 100; return this; };
        p1.move(1, 1);
        check("proto mutation", p1.x === 301 && p1.y === 202);
        Point.prototype.move = origMove;
        p1.move(1, 1);
        check("proto restored", p1.x === 302);
        // Subclass with extra field and super call.
        class Point3 extends Point {
            constructor(x, y, z) { super(x, y); this.z = z; }
            move(dx, dy) { this.z += dx; return super.move(dx, dy); }
        }
        const p3 = new Point3(0, 0, 0);
        for (let i = 0; i < 200; i++) p3.move(1, 2);
        check("subclass", p3.x === 200 && p3.y === 400 && p3.z === 200);
        // Frozen receiver: strict store throws, state unchanged.
        const pf = new Point(1, 1);
        for (let i = 0; i < 200; i++) pf.move(1, 0);
        Object.freeze(pf);
        let threw = false;
        try { pf.move(1, 1); } catch (e) { threw = e instanceof TypeError; }
        check("frozen throws", threw && pf.x === 201);
        // Exception identity; state unchanged after throw.
        const sentinel = new Error("boom");
        const c4 = new Counter(0);
        for (let i = 0; i < 200; i++) c4.inc(1);
        let caught = null;
        try { c4.inc({ valueOf() { throw sentinel; } }); }
        catch (e) { caught = e; }
        check("exception identity",
              caught === sentinel && c4.value === 200
              && c4.history.length === 200);
        // Polymorphic receivers at one call site.
        function callMove(p) { return p.move(1, 1); }
        const pa = new Point(0, 0);
        const pb = { x: 0, y: 0,
                     move(dx, dy) { this.x += dx * 3; this.y += dy * 3; return this; } };
        for (let i = 0; i < 300; i++) { callMove(pa); callMove(pb); }
        check("polymorphic", pa.x === 300 && pb.x === 900);
        // Double fields.
        const pd = new Point(0.5, 1.5);
        for (let i = 0; i < 200; i++) pd.move(0.25, -0.5);
        check("double fields", pd.x === 50.5 && pd.y === -98.5);
    "##;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn regexp_general_match_exec_replace() {
    // General (non-literal) RegExp match/exec/replace/search/test
    // run in the helper (bit 29 IC + InlinePlan BuiltinCall),
    // including the compiled-literal wrapper forms. The literal
    // test wrapper is a regression case: dest == receiver
    // register used to drop the compiled-regexp tracking before
    // conversion, leaving the plan reading an uninitialized
    // spill slot as the receiver.
    let script = r##"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        function eq(actual, expected, name) {
            check(name, JSON.stringify(actual) === JSON.stringify(expected));
        }
        const text = "user@example.com, admin@test.org, x@y.zz, hello 123-4567";
        function warm(fn, n) { let r; for (let i = 0; i < (n || 2000); i++) r = fn(); return r; }
        const reG = /[\w.]+@[\w.]+\.\w+/g;
        eq(warm(() => text.match(reG)),
           ["user@example.com", "admin@test.org", "x@y.zz"], "match g");
        check("match g lastIndex", reG.lastIndex === 0);
        eq(warm(() => text.match(/[\w.]+@[\w.]+\.\w+/g)).length, 3, "match g literal");
        eq(warm(() => "a1b2".match(/\d*/g)), ["", "1", "", "2", ""], "match g empty");
        eq(warm(() => "aaa".match(/b/g)), null, "match g none");
        const m1 = warm(() => /(\d+)-(\d+)/.exec(text));
        eq([m1[0], m1[1], m1[2], m1.index, m1.input === text, m1.groups],
           ["123-4567", "123", "4567", 48, true, undefined], "exec groups");
        const m2 = warm(() => text.match(/(?<a>\d+)-(?<b>\d+)/));
        eq([m2.groups.a, m2.groups.b], ["123", "4567"], "match named");
        const m3 = warm(() => /(?<a>\d+)-(\d+)/d.exec(text));
        eq([m3.indices[0], m3.indices.groups.a], [[48, 56], [48, 51]], "exec indices");
        eq(warm(() => /(x)|(y)/.exec("y").slice(1)), [undefined, "y"], "unmatched group");
        const testLit = s => /ell/.test(s);
        let testSum = 0;
        for (let i = 0; i < 20000; i++) testSum += testLit("hello") ? 1 : 0;
        check("test literal wrapper hot", testSum === 20000);
        const matchW = s => s.match(/[\w.]+@[\w.]+\.\w+/g);
        eq(warm(() => matchW(text)).length, 3, "match wrapper");
        const execW = s => /(\d+)-(\d+)/.exec(s);
        eq(warm(() => execW(text))[2], "4567", "exec wrapper");
        // lastIndex: global exec sequence, sticky test, search.
        const reExec = /\d+/g;
        const seq = [];
        for (let i = 0; i < 2000; i++) {
            reExec.lastIndex = 0; seq.length = 0;
            let mm;
            while ((mm = reExec.exec("a1 b22 c333")) !== null)
                seq.push(mm[0] + "@" + reExec.lastIndex);
        }
        eq(seq, ["1@2", "22@6", "333@11"], "exec g sequence");
        check("exec g reset", reExec.lastIndex === 0);
        const reSticky = /\d+/y;
        eq(warm(() => { reSticky.lastIndex = 1; return reSticky.test("a123"); }),
           true, "test sticky");
        check("test sticky lastIndex", reSticky.lastIndex === 4);
        const reSearch = /\d+/g;
        reSearch.lastIndex = 5;
        eq(warm(() => text.search(reSearch)), 48, "search g");
        check("search lastIndex preserved", reSearch.lastIndex === 5);
        // Replace: $-free fast path, $/function generic.
        eq(warm(() => text.replace(/\d+/g, "#")),
           "user@example.com, admin@test.org, x@y.zz, hello #-#", "replace digits");
        eq(warm(() => "a1b22".replaceAll(/\d+/g, "#")), "a#b#", "replaceAll");
        eq(warm(() => "abc".replace(/(b)/, "[$1]")), "a[b]c", "replace dollar");
        eq(warm(() => "abc".replace(/b/, () => "B")), "aBc", "replace function");
        let threw = false;
        try { "abc".replaceAll(/b/, "B"); } catch (e) { threw = e instanceof TypeError; }
        check("replaceAll non-global throws", threw);
        // Overrides / subclass / own exec after warmup.
        const origMatch = RegExp.prototype[Symbol.match];
        RegExp.prototype[Symbol.match] = function () { return ["overridden"]; };
        eq(text.match(reG), ["overridden"], "Symbol.match override");
        RegExp.prototype[Symbol.match] = origMatch;
        eq(warm(() => text.match(reG), 50).length, 3, "Symbol.match restored");
        class MyRe extends RegExp {}
        eq(warm(() => text.match(new MyRe("\\d+", "g"))), ["123", "4567"], "subclass");
        const ownExec = /\d+/;
        ownExec.exec = () => ["own"];
        eq(text.match(ownExec), ["own"], "own exec");
        eq(warm(() => text.match("\\d+")), ["123"], "match string arg generic");
    "##;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn regexp_match_result_allocation() {
    // Match-result construction: global match collects ranges
    // then fills an exact-size dense array (empty matches share
    // the empty singleton), general replace builds one flat
    // string, and compiled-literal plan ops run without
    // materializing the RegExp object. Result objects keep
    // ordinary mutable-array semantics and property order.
    let script = r##"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        function eq(actual, expected, name) {
            check(name, JSON.stringify(actual) === JSON.stringify(expected));
        }
        function warm(fn, n) { let r; for (let i = 0; i < (n || 2000); i++) r = fn(); return r; }
        const text = "user@example.com, admin@test.org, hello 123-4567";
        // Property order/descriptors and mutation of the result.
        const m = warm(() => /(?<a>\d+)-(\d+)/d.exec(text));
        eq(Object.keys(m), ["0", "1", "2", "index", "input", "groups", "indices"],
           "match keys order");
        eq(Object.keys(m.indices), ["0", "1", "2", "groups"], "indices keys order");
        const dIndex = Object.getOwnPropertyDescriptor(m, "index");
        check("index descriptor", dIndex.writable && dIndex.enumerable && dIndex.configurable);
        check("groups proto null", Object.getPrototypeOf(m.groups) === null);
        check("indices groups proto null",
              Object.getPrototypeOf(m.indices.groups) === null);
        eq([m.groups.a, m.indices.groups.a, m.indices[2]], ["123", [40, 43], [44, 48]],
           "named + indices");
        m[0] = "mutated"; m.index = -1; m.extra = 1; m.length = 1;
        eq([m[0], m.index, m.extra, m.length], ["mutated", -1, 1, 1], "result mutable");
        check("result is array", Array.isArray(m));
        const mNoD = warm(() => /(\d+)/.exec(text));
        check("no indices without d", !("indices" in mNoD));
        check("groups undefined unnamed", mNoD.groups === undefined);
        // Empty captures / empty global matches.
        eq(warm(() => /(x*)/.exec("ab").slice(0)), ["", ""], "empty capture");
        eq(warm(() => "a1b2".match(/\d*/g)), ["", "1", "", "2", ""], "empty global");
        eq(warm(() => "abc".replace(/x*/g, "-")), "-a-b-c-", "replace empty global");
        // Two-byte text/replacement through the flat builder.
        eq(warm(() => "héllo 123 wörld 456".replace(/\d+/g, "ßß")),
           "héllo ßß wörld ßß", "replace two-byte");
        eq(warm(() => "héllo".replace(/l+/g, "😀")), "hé😀o", "replace surrogate repl");
        eq(warm(() => "a😀b😀c".match(/😀/g)), ["😀", "😀"], "match surrogate g");
        eq(warm(() => "a😀b".replace(/😀/, "x")), "axb", "replace surrogate text");
        // Compiled-literal wrappers (no materialization): every op.
        const matchW = s => s.match(/[\w.]+@[\w.]+\.\w+/g);
        eq(warm(() => matchW(text)).length, 2, "compiled match wrapper");
        const replaceW = s => s.replace(/\d+/g, "#");
        eq(warm(() => replaceW(text)),
           "user@example.com, admin@test.org, hello #-#", "compiled replace wrapper");
        const replaceAllW = s => s.replaceAll(/\d+/g, "#");
        eq(warm(() => replaceAllW("a1b22")), "a#b#", "compiled replaceAll wrapper");
        const execW = s => /(?<a>\d+)-(\d+)/.exec(s);
        eq(warm(() => execW(text)).groups.a, "123", "compiled exec wrapper named");
        const testW = s => /\d+-\d+/.test(s);
        eq(warm(() => testW(text)), true, "compiled test wrapper");
        const searchW = s => s.search(/\d+-\d+/);
        eq(warm(() => searchW(text)), 40, "compiled search wrapper");
        // Global/sticky compiled forms stay idempotent per call.
        const testG = s => /\d+/g.test(s);
        let sum = 0;
        for (let i = 0; i < 5000; i++) sum += testG("a1") ? 1 : 0;
        check("compiled global test repeat", sum === 5000);
        // No-match replace returns an equal string; match null.
        eq(warm(() => "abc".replace(/\d+/g, "#")), "abc", "replace no match");
        eq(warm(() => "abc".match(/\d+/g)), null, "match g no match");
    "##;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn number_format_parse_builtin_cache() {
    // Number.prototype.toFixed/toString and global
    // parseFloat/parseInt/Number/String run in the helper
    // (bit 30 IC + InlinePlan BuiltinCall for the methods).
    // Coercion shapes (Number objects, radix != 10, overflow
    // parseInt, valueOf) stay generic.
    let script = r##"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        function eq(actual, expected, name) {
            check(name + " got " + actual, Object.is(actual, expected) || actual === expected);
        }
        function warm(fn, n) { let r; for (let i = 0; i < (n || 2000); i++) r = fn(); return r; }
        eq(warm(() => (3.14159).toFixed(2)), "3.14", "toFixed pi");
        eq(warm(() => (1.005).toFixed(2)), "1.00", "toFixed 1.005");
        eq(warm(() => (2.5).toFixed(0)), "3", "toFixed tie");
        eq(warm(() => (-2.5).toFixed(0)), "-3", "toFixed negative tie");
        eq(warm(() => (-0).toFixed(2)), "0.00", "toFixed -0");
        eq(warm(() => (123.456).toFixed()), "123", "toFixed noarg");
        eq(warm(() => (1e21).toFixed(2)), "1e+21", "toFixed 1e21");
        eq(warm(() => (Infinity).toFixed(2)), "Infinity", "toFixed inf");
        eq(warm(() => (NaN).toFixed(2)), "NaN", "toFixed nan");
        const fixedW = v => v.toFixed(2);
        eq(warm(() => fixedW(9.876)), "9.88", "toFixed wrapper");
        let rangeThrew = false;
        try { warm(() => (1).toFixed(101), 50); }
        catch (e) { rangeThrew = e instanceof RangeError; }
        check("toFixed range throws", rangeThrew);
        eq(warm(() => new Number(1.25).toFixed(1)), "1.3", "toFixed Number object");
        eq(warm(() => (62.5).toString()), "62.5", "toString double");
        eq(warm(() => (-0).toString()), "0", "toString -0");
        eq(warm(() => (255).toString(16)), "ff", "toString radix16 generic");
        const strW = v => v.toString();
        eq(warm(() => strW(1.25)), "1.25", "toString wrapper");
        eq(warm(() => parseFloat("67.5")), 67.5, "parseFloat");
        eq(warm(() => parseFloat("  -12.5e2xyz")), -1250, "parseFloat prefix");
        eq(warm(() => parseFloat("0x10")), 0, "parseFloat hex prefix");
        eq(warm(() => parseFloat("-Infinityx")), -Infinity, "parseFloat -inf");
        check("parseFloat nan", Number.isNaN(warm(() => parseFloat("abc"))));
        eq(warm(() => parseFloat("1e")), 1, "parseFloat 1e");
        eq(warm(() => parseInt("12345", 10)), 12345, "parseInt");
        eq(warm(() => parseInt("0x1f")), 31, "parseInt hex auto");
        eq(warm(() => parseInt("z", 36)), 35, "parseInt z36");
        check("parseInt radix nan", Number.isNaN(warm(() => parseInt("10", 1))));
        eq(warm(() => parseInt("123456789012345678901234567890", 10)),
           1.2345678901234568e29, "parseInt overflow generic");
        eq(warm(() => Number("67.5")), 67.5, "Number string");
        eq(warm(() => Number("0x1f")), 31, "Number hex");
        check("Number -hex nan", Number.isNaN(warm(() => Number("-0x10"))));
        eq(warm(() => Number("")), 0, "Number empty");
        eq(warm(() => String(62.5)), "62.5", "String number");
        eq(warm(() => String(null)), "null", "String null");
        const origFixed = Number.prototype.toFixed;
        Number.prototype.toFixed = function () { return "fixed!"; };
        eq((1.5).toFixed(2), "fixed!", "toFixed override");
        eq(fixedW(1.5), "fixed!", "toFixed wrapper override");
        Number.prototype.toFixed = origFixed;
        eq(warm(() => (1.5).toFixed(2), 50), "1.50", "toFixed restored");
    "##;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn template_literal_string_add_fast_path() {
    // Template interpolation ToString (string identity in generated
    // code, primitive conversion in jit_to_string_fast) and string
    // Add (jit_string_add concat helper) avoid the generic
    // effectful helper per fragment. Object coercion, Symbol
    // TypeError, and tagged templates stay generic, in order.
    let script = r##"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        function eq(actual, expected, name) {
            check(name + " got " + actual, actual === expected);
        }
        function kernel(n) {
            let out = 0;
            for (let k = 0; k < n; k++) {
                const user = { name: "user" + k, age: 20 + (k % 50), city: "Tokyo" };
                let s = "";
                for (let i = 0; i < 50; i++) {
                    s += `Hello ${user.name}, age ${user.age + i}, from ${user.city}! #${i}\n`;
                }
                out += s.length;
            }
            return out;
        }
        eq(kernel(500), 966400, "kernel length");
        function mixed(n) {
            let out = "";
            for (let i = 0; i < n; i++) {
                const o = { toString() { return "obj" + i; } };
                out += `a${"str"}b${i}c${1.5}d${true}e${null}f${undefined}g${10n}h${o}i${-0}j${NaN}k${Infinity}\n`;
                out += "x" + i + "y" + (i % 7) + "z";
                out += `${`nested${i}`}!`;
            }
            return out;
        }
        check("mixed tail", mixed(200).endsWith("nested199!"));
        check("mixed content", mixed(3).includes("astrb2c1.5dtrueenullfundefinedg10hobj2i0jNaNkInfinity"));
        // Coercion order: earlier interpolation converts before a
        // later getter runs.
        let order = [];
        const a = { toString() { order.push("a"); return "A"; } };
        const holder = { get x() { order.push("x"); return "X"; } };
        let ordered = "";
        for (let i = 0; i < 200; i++) { order = []; ordered = `${a}-${holder.x}`; }
        eq(ordered, "A-X", "order result");
        eq(order.join(","), "a,x", "coercion order");
        // Exception identity from object ToString.
        const sentinel = new Error("boom");
        let caught = null;
        function boom(n) {
            let acc = "start";
            for (let i = 0; i < n; i++) {
                acc += `v${i}-${{ toString() { throw sentinel; } }}`;
            }
            return acc;
        }
        try { boom(200); } catch (e) { caught = e; }
        check("exception identity", caught === sentinel);
        // Symbol interpolation and string+Symbol throw TypeError.
        let symErr = null;
        function sym(n) {
            let acc = "";
            for (let i = 0; i < n; i++) { acc += `v${Symbol("s")}`; }
            return acc;
        }
        try { sym(200); } catch (e) { symErr = e; }
        check("symbol TypeError", symErr instanceof TypeError);
        let ssErr = null;
        function ss(n) {
            let acc = "";
            for (let i = 0; i < n; i++) { acc = "x" + Symbol(); }
            return acc;
        }
        try { ss(200); } catch (e) { ssErr = e; }
        check("str+symbol TypeError", ssErr instanceof TypeError);
        // Object valueOf on either side of Add stays generic.
        function ov(n) {
            let acc = "";
            for (let i = 0; i < n; i++) { acc = { valueOf() { return i; } } + "!"; }
            return acc;
        }
        eq(ov(200), "199!", "valueOf+str");
        function so(n) {
            let acc = "";
            for (let i = 0; i < n; i++) { acc = "!" + { valueOf() { return i; } }; }
            return acc;
        }
        eq(so(200), "!199", "str+valueOf");
        // Tagged templates are untouched.
        function tag(parts, ...vals) { return parts.join("|") + "#" + vals.join(","); }
        let tg = "";
        for (let i = 0; i < 200; i++) { tg = tag`a${i}b${"x"}c`; }
        eq(tg, "a|b|c#199,x", "tagged");
        // Unicode, empty operands, BigInt on both sides.
        let u = "";
        for (let i = 0; i < 200; i++) { u = `é${"😀"}${i}𝄞`; }
        eq(u, "é😀199𝄞", "unicode");
        let em = "";
        for (let i = 0; i < 200; i++) { em = "" + "x" + "" + i + ""; }
        eq(em, "x199", "empty");
        let bg = "";
        for (let i = 0; i < 200; i++) { bg = 10n + "!" + i; }
        eq(bg, "10!199", "bigint+str");
        let gb = "";
        for (let i = 0; i < 200; i++) { gb = "!" + 10n + i; }
        eq(gb, "!10199", "str+bigint");
    "##;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn array_pop_inline_cache_and_plan() {
    // Array.prototype.pop dense fast path: bit-24 IC (guard 1)
    // in generated code plus PLAN_BUILTIN_POP for wrappers.
    // Holes (prototype may supply), frozen/sealed, own override,
    // subclass and array-like receivers stay generic.
    let script = r##"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        function eq(actual, expected, name) {
            check(name + " got " + actual, Object.is(actual, expected));
        }
        function drain(a) { let s = 0; while (a.length > 0) s += a.pop(); return s; }
        const popWrap = a => a.pop();
        let total = 0;
        for (let i = 0; i < 20000; i++) {
            total += drain([1, 2, 3, 4]);
            total += popWrap([5, 6]);
        }
        eq(total, 20000 * 10 + 20000 * 6, "drain");
        // Stack walk shape (treeTraversal iterative part).
        function build(d, v) {
            if (d === 0) return { v, left: null, right: null };
            return { v, left: build(d - 1, v * 2 + 1), right: build(d - 1, v * 2 + 2) };
        }
        function sum(n) {
            if (n === null) return 0;
            return n.v + sum(n.left) + sum(n.right);
        }
        let acc = 0;
        for (let k = 0; k < 300; k++) {
            const root = build(10, k % 7);
            acc += sum(root) % 100000;
            const stack = [root];
            let count = 0;
            while (stack.length > 0) {
                const node = stack.pop();
                count++;
                if (node.left) stack.push(node.left);
                if (node.right) stack.push(node.right);
            }
            acc += count;
        }
        eq(acc, 27134997, "tree");
        eq([].pop(), undefined, "empty");
        const holey = [1, , 3];
        eq(holey.pop(), 3, "holey top");
        eq(holey.length, 2, "holey len");
        Array.prototype[1] = 99;
        const holey2 = [1, , 3];
        holey2.pop();
        eq(holey2.pop(), 99, "proto hole");
        delete Array.prototype[1];
        const frozen = Object.freeze([1, 2]);
        let froze = false;
        try { frozen.pop(); } catch (e) { froze = e instanceof TypeError; }
        check("frozen throws", froze);
        eq(frozen.length, 2, "frozen len");
        const ov = [1, 2, 3];
        ov.pop = () => 42;
        eq(ov.pop(), 42, "own override");
        eq(ov.length, 3, "override len");
        class MyArr extends Array {}
        const sub = new MyArr(1, 2, 3);
        eq(sub.pop(), 3, "subclass");
        eq(sub.length, 2, "subclass len");
        eq(Array.prototype.pop.call({ 0: "a", 1: "b", length: 2 }), "b", "array-like");
        const sparse = [];
        sparse.length = 100000;
        sparse[99999] = 7;
        eq(sparse.pop(), 7, "sparse");
        eq(sparse.pop(), undefined, "sparse hole");
        // Deep recursion and exception identity through recursive
        // short activations (adaptive backoff territory).
        function deep(n) { return n === 0 ? 0 : deep(n - 1) + 1; }
        eq(deep(5000), 5000, "deep");
        const sentinel = new Error("x");
        function boom(n) { if (n === 0) throw sentinel; return boom(n - 1); }
        let caught = null;
        try { boom(500); } catch (e) { caught = e; }
        check("exception identity", caught === sentinel);
        // Polymorphic node shapes.
        const poly = [
            { v: 1, left: null, right: null },
            { v: 2, left: { v: 3, left: null, right: null }, right: null },
        ];
        let ps = 0;
        for (let i = 0; i < 20000; i++) ps += sum(poly[i % 2]);
        eq(ps, 10000 * 1 + 10000 * 5, "poly");
    "##;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn map_set_for_each_fusion_and_iterator_fast_paths() {
    // Map/Set forEach callback stub driver (scope-store plans),
    // GetIterator/IteratorClose fast paths for intrinsic
    // Array/Map/Set iterables, and short flat string concat
    // (fresh "k"+i keys are flat, so Map/Set probes and the
    // dynamic string-key cache hit without flattening).
    // Mutation during forEach, thisArg, exception identity,
    // subclass/override/wrong-receiver, @@iterator and
    // iterator `return` overrides stay generic-correct.
    let script = r##"
function eq(a,b,m){if(!Object.is(a,b))throw Error(m+" "+a+" !== "+b);}
let out=0;
// Warm up fusion sites (mature after 8) with scope-store callbacks.
for(let k=0;k<50;k++){
  const m=new Map(); for(let i=0;i<20;i++)m.set("k"+i,i);
  const s=new Set(); for(let i=0;i<20;i++)s.add(i);
  m.forEach((v,key)=>{out+=v+key.length;});
  s.forEach(v=>{out+=v%7;});
}
// Mutation during forEach: added visited, deleted-before-visit skipped.
{
  const m=new Map([["a",1],["b",2],["c",3]]);
  const seen=[];
  for(let k=0;k<20;k++){
    seen.length=0;
    const mm=new Map(m);
    mm.forEach((v,key)=>{seen.push(key); if(key==="a"){mm.set("d",4); mm.delete("b");}});
    eq(seen.join(","),"a,c,d","map forEach mutation");
  }
  const s=new Set([1,2,3]);
  for(let k=0;k<20;k++){
    seen.length=0;
    const ss=new Set(s);
    ss.forEach(v=>{seen.push(v); if(v===1){ss.add(4); ss.delete(2);}});
    eq(seen.join(","),"1,3,4","set forEach mutation");
  }
}
// thisArg, strict/sloppy this.
{
  const m=new Map([["a",1]]);
  const ctx={n:41};
  for(let k=0;k<20;k++){
    let got=0;
    m.forEach(function(v){got=this.n+v;},ctx);
    eq(got,42,"thisArg object");
  }
}
// Exception identity from stub-miss callback.
{
  const s=new Set(["x"]);
  const sentinel=new Error("boom");
  for(let k=0;k<20;k++){
    let caught=null;
    try{ s.forEach(v=>{out+=v.length; throw sentinel;}); }catch(e){caught=e;}
    eq(caught,sentinel,"exception identity");
  }
}
// Scope store then miss-capable op on string value (re-execute once).
{
  const s=new Set([1,"x",3]);
  for(let k=0;k<20;k++){
    let sum=0;
    s.forEach(v=>{sum+=v+1;});
    eq(sum,"2x14","scope store miss re-execute");
  }
  // Store before arg-prop read: plan must not double-store on miss.
  const objs=new Set([{x:1},{x:2},{}]);
  for(let k=0;k<20;k++){
    let sum=0;
    objs.forEach(v=>{sum+=1; sum+=v.x||0;});
    eq(sum,6,"store then arg prop");
  }
}
// Subclass, override, wrong receiver, non-callable.
{
  class MyMap extends Map {}
  const mm=new MyMap([["a",5]]);
  for(let k=0;k<20;k++){let sum=0; mm.forEach(v=>{sum+=v;}); eq(sum,5,"subclass forEach");}
  const m=new Map([["a",1]]);
  const orig=Map.prototype.forEach;
  Map.prototype.forEach=function(cb){cb(99,"z",this);};
  let got=0; m.forEach(v=>{got=v;}); eq(got,99,"override forEach");
  Map.prototype.forEach=orig;
  let threw=false;
  try{ Map.prototype.forEach.call({},()=>{}); }catch(e){threw=e instanceof TypeError;}
  eq(threw,true,"wrong receiver");
  threw=false;
  try{ m.forEach(42); }catch(e){threw=e instanceof TypeError;}
  eq(threw,true,"non-callable");
}
// GetIterator fast path: destructure, for-of, overrides.
for(let k=0;k<50;k++){
  const m=new Map([["a",1],["b",2]]);
  let sum=0;
  for(const [key,v] of m) sum+=v+key.length;
  eq(sum,5,"map destructure");
  const s=new Set([1,2,3]);
  sum=0; for(const v of s) sum+=v;
  eq(sum,6,"set for-of");
  const a=[10,20];
  sum=0; for(const v of a) sum+=v;
  eq(sum,30,"array for-of");
  const [x,y]=a; eq(x+y,30,"array destructure");
}
{
  const a=[1,2,3];
  a[Symbol.iterator]=function(){return {next(){return {done:true};}};};
  let count=0; for(const v of a) count++;
  eq(count,0,"own @@iterator override");
  const m=new Map([["a",1]]);
  const orig=Map.prototype[Symbol.iterator];
  Map.prototype[Symbol.iterator]=function(){return {next(){return {done:true};}};};
  count=0; for(const e of m) count++;
  eq(count,0,"proto @@iterator override");
  Map.prototype[Symbol.iterator]=orig;
}
// IteratorClose: return method must be called when present.
{
  const a=[1,2,3];
  let closed=0;
  const it=a[Symbol.iterator]();
  // Destructure with early completion triggers close on the
  // array iterator; add return to its prototype chain.
  const proto=Object.getPrototypeOf(it);
  proto.return=function(){closed++; return {};};
  for(let k=0;k<20;k++){const [x]=a; eq(x,1,"destructure first");}
  eq(closed,20,"iterator return called");
  delete proto.return;
  closed=0;
  for(let k=0;k<20;k++){const [x]=a;}
  eq(closed,0,"iterator return removed");
}
// Short flat concat keys: content equality across fresh keys.
for(let k=0;k<100;k++){
  const m=new Map();
  for(let i=0;i<50;i++){const key="k"+(i%10); m.set(key,(m.get(key)||0)+i);}
  eq(m.size,10,"flat concat key size");
  eq(m.get("k3"),3+13+23+33+43,"flat concat key value");
  const o={};
  for(let i=0;i<20;i++){o["p"+(i%5)]=i;}
  eq(o.p4,19,"flat concat prop key");
  eq(("ab"+"cd"),"abcd","concat value");
  eq(("é"+"é").length,2,"two-byte concat");
  let s=""; for(let i=0;i<100;i++)s+="x";
  eq(s.length,100,"long concat chain");
}

    "##;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(cx, script);
    });
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn map_set_iterator_next_and_canonical_short_strings() {
    // Map/Set IteratorNext helper fast path (direct state advance,
    // no result object) and canonical short-string cache for
    // fresh concat keys. Mutation during iteration, exhausted
    // iterator reuse, next override, subclass, pair freshness,
    // and content-equal fresh keys must stay exact.
    let script = r##"
function eq(a,b,m){if(!Object.is(a,b))throw Error(m+" "+a+" !== "+b);}
let out=0;
for(let k=0;k<200;k++){
  const m=new Map(); const s=new Set();
  for(let i=0;i<50;i++){const key="k"+(i%10); m.set(key,(m.get(key)||0)+i); s.add(i%20);}
  eq(m.size,10,"canonical key size");
  eq(m.get("k3"),3+13+23+33+43,"canonical key value");
  let sum=0; for(const [key,v] of m) sum+=v+key.length;
  let vsum=0; for(const v of m.values()) vsum+=v;
  let ksum=0; for(const key of m.keys()) ksum+=key.length;
  let ssum=0; for(const v of s) ssum+=v;
  let esum=0; for(const [a,b] of s.entries()) esum+=a+b;
  out+=sum+vsum+ksum+ssum+esum;
  // Fresh concat strings remain content-equal everywhere.
  eq(("ab"+"cd")===("abc"+"d"),true,"concat equality");
  const o={}; o["x"+1]=7; eq(o.x1,7,"canonical prop key");
}
// Mutation during for-of: added visited, deleted skipped.
for(let k=0;k<50;k++){
  const m=new Map([["a",1],["b",2],["c",3]]);
  const seen=[];
  for(const [key] of m){seen.push(key); if(key==="a"){m.set("d",4); m.delete("b");}}
  eq(seen.join(","),"a,c,d","map iter mutation");
  const s=new Set([1,2,3]);
  const sseen=[];
  for(const v of s){sseen.push(v); if(v===1){s.add(4); s.delete(2);}}
  eq(sseen.join(","),"1,3,4","set iter mutation");
  // Resize/tombstone following during iteration.
  const big=new Map();
  for(let i=0;i<10;i++)big.set(i,i);
  let count=0;
  for(const [key] of big){count++; if(key===0)for(let i=10;i<200;i++)big.set(i,i);}
  eq(count,200,"iter resize");
}
// Exhausted iterator stays done; pair arrays are fresh.
for(let k=0;k<50;k++){
  const m=new Map([["a",1]]);
  const it=m[Symbol.iterator]();
  const first=it.next();
  eq(first.done,false,"first done");
  eq(first.value[0],"a","pair key");
  first.value[0]="mutated";
  eq(it.next().done,true,"exhausted");
  eq(it.next().done,true,"exhausted again");
  eq([...m][0][0],"a","pair freshness");
}
// next override and subclass stay generic-correct.
for(let k=0;k<50;k++){
  class MyMap extends Map {}
  const mm=new MyMap([["a",5]]);
  let sum=0; for(const v of mm.values())sum+=v;
  eq(sum,5,"subclass values");
  const m=new Map([["a",1]]);
  const proto=Object.getPrototypeOf(m[Symbol.iterator]());
  const orig=proto.next;
  proto.next=function(){return {value:["z",9],done:false};};
  try{
    const it=m[Symbol.iterator]();
    // GetIterator fast path revalidates next identity, so the
    // override is observed either at creation or first step.
    const r=it.next();
    eq(r.value[0],"z","next override");
  } finally { proto.next=orig; }
  let sum2=0; for(const v of m.values())sum2+=v;
  eq(sum2,1,"next restored");
}
if(out<=0)throw Error("out");
"##;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(cx, script);
    });
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn copy_data_properties_and_object_own_fast_paths() {
    // CopyDataProperties fast path (object spread/rest) and
    // Object.values/keys/entries inline cache: getter
    // order/count, Symbol keys, non-enumerable skipping,
    // computed rest exclusion, integer-key order, wide objects,
    // delete/map-mode sources, proto exclusion, override after
    // warmup, and exception identity stay generic-correct.
    let script = r##"
function eq(a,b,m){if(!Object.is(a,b))throw Error(m+" "+a+" !== "+b);}
function hot(fn){let r; for(let i=0;i<200;i++)r=fn(i); return r;}
const sym=Symbol("s");
eq(hot(()=>{const m={...{a:1,b:2,c:3},c:9,d:4}; return m.a+m.b+m.c+m.d+Object.keys(m).join(",");}),
   "16a,b,c,d","spread");
eq(hot(()=>( {...null,...undefined,a:1}).a),1,"spread nullish");
eq(hot(()=>{const m={..."ab"}; return m[0]+m[1]+Object.keys(m).join(",");}),"ab0,1","spread string");
let log=[];
const src={};
Object.defineProperty(src,"x",{enumerable:true,get(){log.push("x"); return 1;}});
Object.defineProperty(src,"y",{enumerable:true,get(){log.push("y"); return 2;}});
Object.defineProperty(src,"z",{enumerable:false,get(){log.push("z"); return 3;}});
eq(hot(()=>{log=[]; const m={...src}; return m.x+","+m.y+","+("z" in m)+","+log.join(",");}),
   "1,2,false,x,y","spread getter order");
eq(hot(()=>{const m={...{[sym]:7,a:1}}; return m[sym]+m.a;}),8,"spread symbol");
eq(hot(()=>{const {a,...rest}={a:1,[sym]:7,b:2}; return a+rest[sym]+rest.b+Object.keys(rest).join(",");}),
   "10b","rest symbol");
let called=0;
const src2={a:1};
Object.defineProperty(src2,"h",{enumerable:false,value:9});
Object.defineProperty(src2,"g",{enumerable:false,get(){called++; return 9;}});
eq(hot(()=>{const m={...src2}; return m.a+","+("h" in m)+","+("g" in m)+","+called;}),
   "1,false,false,0","non-enumerable skipped");
eq(hot(()=>{const k="b"; const {[k]:v,...rest}={a:1,b:2,c:3}; return v+Object.keys(rest).join(",");}),
   "2a,c","rest computed exclusion");
let threw="";
try{hot(()=>{const {...rest}=null; return rest;});}catch(e){threw=e.constructor.name;}
eq(threw,"TypeError","rest null throws");
eq(hot(()=>{const {a=5,b=6}={a:undefined,b:2}; return a+b;}),7,"defaults");
eq(hot(()=>{const m={...Object.freeze({a:1,b:2}),b:3}; return m.a+m.b;}),4,"frozen source");
eq(hot(()=>Object.keys({...{b:1,2:2,1:3,a:4}}).join(",")),"1,2,b,a","integer keys");
eq(hot(()=>Object.values({b:2,a:1,[sym]:9}).join(",")),"2,1","values");
eq(hot(()=>Object.keys({b:2,a:1,[sym]:9}).join(",")),"b,a","keys");
eq(hot(()=>Object.entries({b:2,a:1}).map(p=>p.join("=")).join(",")),"b=2,a=1","entries");
eq(hot(()=>Object.values({2:"b",1:"a",c:"d"}).join(",")),"a,b,d","values integer keys");
let vlog=[];
const vsrc={};
Object.defineProperty(vsrc,"x",{enumerable:true,get(){vlog.push("x"); return 1;}});
eq(hot(()=>{vlog=[]; return Object.values(vsrc).join(",")+":"+vlog.join(",");}),"1:x","values getter");
threw="";
try{hot(()=>Object.values(null));}catch(e){threw=e.constructor.name;}
eq(threw,"TypeError","values null throws");
eq(hot(()=>Object.values("ab").join(",")),"a,b","values string");
eq(hot(()=>{const v=Object.values; return v.call(null,{a:1}).join(",");}),"1","values detached");
const savedValues=Object.values;
hot(()=>Object.values({a:1}));
Object.values=()=>["overridden"];
eq(hot(()=>Object.values({a:1})[0]),"overridden","values override");
Object.values=savedValues;
eq(hot(()=>Object.values({a:1})[0]),1,"values restored");
const sentinel=new Error("boom");
const esrc={};
Object.defineProperty(esrc,"x",{enumerable:true,get(){throw sentinel;}});
let caught=null;
try{hot(()=>({...esrc}));}catch(e){caught=e;}
eq(caught,sentinel,"getter exception identity");
eq(hot(()=>{const o={}; for(let i=0;i<30;i++)o["k"+i]=i;
  const m={...o,k0:99}; const {k1,...rest}=m;
  return m.k0+","+m.k29+","+k1+","+rest.k29+","+Object.values(rest).length;}),
  "99,29,1,29,29","wide object");
eq(hot(()=>{const o={a:1,b:2,c:3}; delete o.b; const m={...o}; return m.a+","+("b" in m)+","+m.c;}),
   "1,false,3","after delete");
eq(hot(()=>{const o=Object.create({p:9}); o.a=1; const m={...o}; return m.a+","+("p" in m);}),
   "1,false","proto not copied");
eq(hot(()=>{const base={a:1,b:2,c:3,d:4,e:5};
  const merged={...base,c:7,f:6}; const {a,c,f,...rest}=merged;
  const arr=[a,c,f,...Object.values(rest)];
  const [first,second,...tail]=arr;
  return first+second+tail.length+tail[0];}),18,"kernel shape");
    "##;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(cx, script);
    });
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn raw_value_across_allocation_regression() {
    // Regression: helpers held raw Values/HeapPtrs across
    // allocations that can GC and move them (jit_string_add flat
    // concat segfaulted on regexMatch -> numberFormat kernel
    // order). Every path below feeds rope (concat) operands so
    // flattening/conversion allocates, interleaved with churn;
    // the GC-stress variant collects at safepoints so stale raw
    // copies would deref moved objects.
    let script = r##"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        function eq(actual, expected, name) {
            check(name + " got " + actual, actual === expected);
        }
        let churn = [];
        function allocChurn(i) {
            churn.push({ a: i, b: "s" + i, c: [i, i + 1] });
            if (churn.length > 64) churn = churn.slice(32);
        }
        // String Add: right-side number conversion allocates
        // after the left string is read (the original segfault).
        function fmt(n) {
            let out = "";
            for (let i = 0; i < n; i++) {
                allocChurn(i);
                out = "v" + parseFloat("1.5") + ":" + (i % 7);
                out = ("ab" + (i % 10)) + (i * 1.5);
            }
            return out;
        }
        eq(fmt(3000), "ab9" + (2999 * 1.5), "string add");
        // Literal replace/search/test with rope text, pattern,
        // and replacement.
        function lit(n) {
            let out = "";
            for (let i = 0; i < n; i++) {
                allocChurn(i);
                const text = "hello " + "world" + (i % 3);
                out = text.replace("o", "0" + "x");
                out += text.replace(/l/g, "L" + "!");
                out += text.search(/wor/);
                out += /ell/.test(text) ? "y" : "n";
            }
            return out;
        }
        eq(lit(3000), "hell0x world2heL!L!o worL!d26y", "literal");
        // General RegExp replace/match/exec with rope operands.
        function gen(n) {
            let out = "";
            for (let i = 0; i < n; i++) {
                allocChurn(i);
                const text = "a1b2" + "c3" + (i % 5);
                out = text.replace(/[0-9]/g, "#" + "!");
                out += text.match(/[a-z][0-9]/g).join(",");
                const m = /([a-z])([0-9])/.exec(text);
                out += m[1] + m[2] + m.index;
            }
            return out;
        }
        check("general regexp", gen(3000).startsWith("a#!b#!c#!"));
        // Split with rope receiver and rope separator; join.
        function spl(n) {
            let out = "";
            for (let i = 0; i < n; i++) {
                allocChurn(i);
                const text = "x-y" + "-z" + (i % 4);
                out = text.split("-" + "").join("|" + "");
            }
            return out;
        }
        eq(spl(3000), "x|y|z3", "split join");
        // Map set with rope key: value identity must survive
        // key flattening allocation.
        function mapSet(n) {
            const m = new Map();
            let last = null;
            for (let i = 0; i < n; i++) {
                allocChurn(i);
                last = { i };
                m.set("key" + i, last);
            }
            return m.get("key" + (n - 1)) === last && m.size === n;
        }
        check("map set rope key", mapSet(3000));
        // Primitive method fetch (mega IC primitive entry).
        function prim(n) {
            let out = "";
            for (let i = 0; i < n; i++) {
                allocChurn(i);
                out = (i * 1.25).toFixed(1) + (i % 2 === 0).toString();
            }
            return out;
        }
        eq(prim(3000), (2999 * 1.25).toFixed(1) + "false", "primitive method");
        // Dynamic string-key transition store + read back.
        function strkey(n) {
            let out = 0;
            for (let i = 0; i < n; i++) {
                allocChurn(i);
                const o = {};
                for (let j = 0; j < 20; j++) o["k" + j] = j + i;
                out = o["k" + 19];
            }
            return out;
        }
        eq(strkey(3000), 19 + 2999, "strkey transition");
        // Fusion with object thisArg across result allocation.
        function fus(n) {
            const ctx = { mul: 3 };
            let out = 0;
            for (let i = 0; i < n; i++) {
                allocChurn(i);
                out = [1, 2, 3].map(function (x) { return x * this.mul; }, ctx)[2];
            }
            return out;
        }
        eq(fus(3000), 9, "fusion thisArg");
    "##;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn recursive_inline_plan() {
    // Self-recursive pure plans re-enter natively (fib/tail/
    // tree-sum shapes); any miss unwinds to re-execute the
    // whole call generically, so identity changes, type
    // changes, getter throws, and deep-recursion RangeError
    // keep interpreter semantics. Mutual recursion misses the
    // identity guard and the plan is eventually dropped.
    let script = r##"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        function eq(actual, expected, name) {
            check(name + " got " + actual, Object.is(actual, expected) || actual === expected);
        }
        function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
        for (let k = 0; k < 50; k++) eq(fib(20), 6765, "fib");
        eq(fib(10.5), fib(10.5), "fib double");
        eq(fib(-3), -3, "fib negative");
        function build(d, v) {
            if (d === 0) return { v, left: null, right: null };
            return { v, left: build(d - 1, v * 2 + 1), right: build(d - 1, v * 2 + 2) };
        }
        function sum(node) {
            if (node === null) return 0;
            return node.v + sum(node.left) + sum(node.right);
        }
        const root = build(12, 1);
        let expected = 0;
        for (let k = 0; k < 50; k++) expected = sum(root);
        eq(expected, sum(root), "tree sum stable");
        eq(sum(null), 0, "sum null");
        eq(sum({ v: 1, left: { v: 2, left: null, right: null }, right: null }), 3,
           "sum other shape");
        function tail(n, acc) { return n === 0 ? acc : tail(n - 1, acc + n); }
        for (let k = 0; k < 50; k++) eq(tail(1000, 0), 500500, "tail");
        function isEven(n) { return n === 0 ? true : isOdd(n - 1); }
        function isOdd(n) { return n === 0 ? false : isEven(n - 1); }
        for (let k = 0; k < 600; k++) eq(isEven(100), true, "mutual");
        // Global identity change is observed by recursive calls.
        const origFib = fib;
        fib = function (n) { return 42; };
        eq(origFib(10), 84, "reassigned global");
        fib = origFib;
        eq(fib(15), 610, "restored global");
        // Deep recursion throws RangeError, never crashes.
        let threw = false;
        try { tail(1000000, 0); } catch (e) { threw = e instanceof RangeError; }
        check("deep recursion throws", threw);
        // Getter introduced after warmup throws with identity.
        function walk(n) { if (n === null) return 0; return n.v + walk(n.left); }
        const w = { v: 1, left: { v: 2, left: null } };
        for (let k = 0; k < 50; k++) eq(walk(w), 3, "walk");
        const sentinel = new Error("boom");
        Object.defineProperty(w, "v", { get() { throw sentinel; } });
        let caught = null;
        try { walk(w); } catch (e) { caught = e; }
        check("getter throw identity", caught === sentinel);
    "##;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn inline_plan_expansion() {
    // Round C4: polymorphic 2-4-way plans, scope-store fusion
    // callbacks, CallArg return-continuation plans,
    // callee-internal loops, and mutual recursion plans. Every
    // miss re-executes generically, so identity/type changes,
    // throw identity, and RangeError keep interpreter
    // semantics; written arguments are shadowed so argv and
    // fusion driver slots stay pristine across a miss.
    let script = r##"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        function eq(actual, expected, name) {
            check(name + " got " + actual, Object.is(actual, expected));
        }
        // Polymorphic plans.
        function pa(x) { return x * 2 + 1; }
        function pb(x) { return x * 3 - 1; }
        function pc(x) { return x + 7; }
        function pd(x) { return x * x % 97; }
        const fs = [pa, pb, pc, pd];
        let out = 0;
        for (let i = 0; i < 20000; i++) out += fs[i & 3](i % 100);
        let want = 0;
        for (let i = 0; i < 20000; i++)
            want += [x => x * 2 + 1, x => x * 3 - 1, x => x + 7,
                     x => x * x % 97][i & 3](i % 100);
        eq(out, want, "poly4");
        function pv(o) { return o.v * 2; }
        function pw(o) { return o.w + 1; }
        out = 0;
        for (let i = 0; i < 20000; i++) out += (i & 1 ? pw : pv)({ v: 3, w: 4 });
        eq(out, 20000 * 5.5, "poly argprop");
        // Scope-store fusion.
        const arr = [];
        for (let i = 0; i < 100; i++) arr.push(i);
        for (let k = 0; k < 200; k++) {
            let acc = 0;
            arr.forEach(x => { acc += x * 2; });
            eq(acc, 9900, "forEachAcc");
            acc = 0;
            const r = arr.map(x => { acc += x; return x + 1; });
            eq(acc, 4950, "mapAcc");
            eq(r[99], 100, "mapAcc result");
        }
        const sentinel = new Error("boom");
        let caught = null;
        try {
            arr.forEach(x => { if (x === 50) throw sentinel; });
        } catch (e) { caught = e; }
        check("fusion throw identity", caught === sentinel);
        // CallArg return continuation.
        function step(v, cb) { cb(v + 1); }
        let v = 0;
        for (let k = 0; k < 5000; k++) {
            v = k;
            for (let i = 0; i < 100; i++) step(v, (x) => { v = x * 2 - 1; });
        }
        check("callback finite", Number.isFinite(v));
        function step2(v, cb) { const r = cb(v + 1); return r + 1; }
        let ret = 0;
        for (let k = 0; k < 10000; k++) ret = step2(k, (x) => x * 2);
        eq(ret, 20001, "callarg return value");
        let typeThrew = false;
        try { step(1, 42); } catch (e) { typeThrew = e instanceof TypeError; }
        check("callarg TypeError", typeThrew);
        caught = null;
        try {
            for (let k = 0; k < 10000; k++)
                step(k, (x) => { if (x === 5000) throw sentinel; });
        } catch (e) { caught = e; }
        check("callarg throw identity", caught === sentinel);
        // Callee-internal loops (incl. written-argument shadow).
        function sumTo(n) {
            let s = 0;
            for (let i = 0; i < n; i++) s += i * 3 - 1;
            return s;
        }
        out = 0;
        for (let k = 0; k < 20000; k++) out += sumTo(50);
        eq(out, 20000 * sumTo(50), "loop callee");
        function decLoop(n) { let s = 0; while (n > 0) { s += n; n--; } return s; }
        out = 0;
        for (let k = 0; k < 20000; k++) out += decLoop(100);
        eq(out, 20000 * 5050, "arg-write loop");
        function missingArg(x, y) { y = 5; return x + y; }
        out = 0;
        for (let k = 0; k < 20000; k++) out += missingArg(1);
        eq(out, 20000 * 6, "missing arg write");
        // Mutual recursion plans (global and scope-captured).
        function isEven(n) { return n === 0 ? true : isOdd(n - 1); }
        function isOdd(n) { return n === 0 ? false : isEven(n - 1); }
        for (let k = 0; k < 2000; k++) {
            eq(isEven(1000), true, "mutual even");
            eq(isOdd(999), true, "mutual odd");
        }
        const origOdd = isOdd;
        isOdd = function (n) { return true; };
        eq(isEven(3), true, "mutual reassign");
        isOdd = origOdd;
        eq(isEven(3), false, "mutual restored");
        function makeMutual() {
            const ev = n => n === 0 ? true : od(n - 1);
            const od = n => n === 0 ? false : ev(n - 1);
            return ev;
        }
        const ev = makeMutual();
        for (let k = 0; k < 2000; k++) eq(ev(500), true, "scope mutual");
        let threw = false;
        try { isEven(10000000); } catch (e) { threw = e instanceof RangeError; }
        check("mutual deep RangeError", threw);
    "##;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn named_store_function_compiles_non_stats() {
    // Regression: the store mega-miss jump referenced a dynasm local
    // label (`>miss_restore`) that only the fusion driver defines, so
    // finalize() failed and every function containing SetNamedProperty
    // silently never compiled outside stats mode (propWrite/protoRead
    // ran interpreted). Stats mode bypasses this route, so observe
    // compilation via the code dump in a child process instead.
    const CHILD: &str = "BRIMSTONE_TEST_STORE_COMPILE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rust::jit::named_store_function_compiles_non_stats",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("BRIMSTONE_JIT_DUMP", "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "store-compile subprocess failed: {stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "child test did not run: {stdout}\n{stderr}");
        assert!(stderr.contains("jit-code"), "store function did not compile: {stderr}");
        return;
    }

    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(
            cx,
            r#"
            function propWrite(n) {
                const o = { x: 0, y: 0 };
                for (let i = 0; i < n; i++) { o.x = i; o.y = o.x + 1; }
                return o.y;
            }
            if (propWrite(200000) !== 200000) throw Error('wrong result');
            function P() { this.a = 4; }
            P.prototype.b = 6;
            const o = new P();
            let s = 0;
            for (let i = 0; i < 200000; i++) s += o.a + o.b;
            if (s !== 2000000) throw Error('wrong proto result ' + s);
            "#,
        );
    });
}

#[test]
fn planless_inline_site_last_cache() {
    // A call site whose callee has no inline plan (step calls its
    // callback argument) is recorded once and then skipped via the
    // last-planless-site cache. Changing the callee at the same
    // site afterwards must still record and mature a plan, and
    // template Add chains (rope-preferring concat helper) must
    // keep exact contents.
    let script = r##"
        function check(name, cond) { if (!cond) throw Error("FAIL " + name); }
        function step(v, cb) { cb(v + 1); }
        let out = 0;
        for (let k = 0; k < 2000; k++) {
            let v = k;
            for (let i = 0; i < 100; i++) step(v, (x) => { v = x * 2 - 1; });
            out += v % 100003;
        }
        check("chain " + out, out === 99937455);
        function leaf(x) { return x * 3 + 1; }
        let f = step;
        let s = 0;
        for (let i = 0; i < 100000; i++) s += f(i, (x) => x);
        check("step result undefined", Number.isNaN(s));
        f = leaf;
        let t = 0;
        for (let i = 0; i < 100000; i++) t += f(i);
        check("leaf after switch " + t, t === 14999950000);
        let str = "";
        for (let i = 0; i < 1000; i++) str += `a${i}b${"x" + i}c\n`;
        check("template chain length " + str.length, str.length === 10780);
        check("template chain tail", str.endsWith("a999bx999c\n"));
    "##;
    run(script, false, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn epoch_read_preludes_mutation_and_override() {
    // Epoch preludes (repatching v2) only exist outside stats
    // mode: proto/external/primitive/global read sites are
    // rewritten to specialized forms checking the guard shape's
    // or global property's validity epoch. Every mutation class
    // that stales a cached read must miss and refill: prototype
    // overwrite/shadow/delete/accessor conversion, ancestor
    // shadowing, setPrototypeOf, builtin method override
    // (number/bool/string), global accessor conversion and
    // delete/recreate. A plain global value store must be seen
    // without invalidation.
    let script = r##"
        function check(name, got, want) {
            if (!Object.is(got, want)) throw Error(name + ": got " + got + " want " + want);
        }
        function hot(f, n) { let s = 0; for (let i = 0; i < n; i++) s += f(); return s; }
        function C() { this.a = 1; }
        C.prototype.x = 7;
        const o = new C();
        check("proto", hot(() => o.x, 200000), 1400000);
        C.prototype.x = 8;
        check("proto overwrite", hot(() => o.x, 200000), 1600000);
        o.x = 9;
        check("proto shadow", hot(() => o.x, 200000), 1800000);
        delete o.x;
        check("proto unshadow", hot(() => o.x, 200000), 1600000);
        Object.defineProperty(C.prototype, "x", { get() { return 11; }, configurable: true });
        check("proto accessor", hot(() => o.x, 200000), 2200000);
        Object.defineProperty(C.prototype, "x", { value: 12, writable: true, configurable: true });
        check("proto data again", hot(() => o.x, 200000), 2400000);
        delete C.prototype.x;
        check("proto deleted", hot(() => o.x || 3, 200000), 600000);
        C.prototype.x = 13;
        const mid = Object.create(C.prototype);
        const leaf = Object.create(mid);
        check("chain", hot(() => leaf.x, 200000), 2600000);
        mid.x = 21;
        check("chain shadow", hot(() => leaf.x, 200000), 4200000);
        delete mid.x;
        check("chain unshadow", hot(() => leaf.x, 200000), 2600000);
        Object.setPrototypeOf(leaf, { x: 31 });
        check("setPrototypeOf", hot(() => leaf.x, 200000), 6200000);
        const ext = {};
        for (let j = 0; j < 20; j++) ext["p" + j] = j;
        check("external", hot(() => ext.p19, 200000), 3800000);
        ext.p19 = 100;
        check("external overwrite", hot(() => ext.p19, 200000), 20000000);
        function D() {}
        for (let j = 0; j < 20; j++) D.prototype["q" + j] = j + 1;
        const d = new D();
        check("proto external", hot(() => d.q19, 200000), 4000000);
        D.prototype.q19 = 50;
        check("proto external overwrite", hot(() => d.q19, 200000), 10000000);
        check("num method", hot(() => (1.5).toString().length, 200000), 600000);
        const origNum = Number.prototype.toString;
        Number.prototype.toString = function () { return "zzzzz"; };
        check("num override", hot(() => (1.5).toString().length, 200000), 1000000);
        Number.prototype.toString = origNum;
        check("num restored", hot(() => (1.5).toString().length, 200000), 600000);
        check("bool method", hot(() => true.toString().length, 200000), 800000);
        check("string method", hot(() => "abc".toUpperCase().length, 200000), 600000);
        const origUpper = String.prototype.toUpperCase;
        String.prototype.toUpperCase = function () { return "wxyz"; };
        check("string override", hot(() => "abc".toUpperCase().length, 200000), 800000);
        String.prototype.toUpperCase = origUpper;
        check("string restored", hot(() => "abc".toUpperCase().length, 200000), 600000);
        globalThis.g = 3;
        check("global", hot(() => g, 200000), 600000);
        g = 4;
        check("global store", hot(() => g, 200000), 800000);
        globalThis.g = 5;
        check("globalThis store", hot(() => g, 200000), 1000000);
        Object.defineProperty(globalThis, "g", { get() { return 6; }, configurable: true });
        check("global accessor", hot(() => g, 200000), 1200000);
        Object.defineProperty(globalThis, "g", { value: 7, writable: true, configurable: true });
        check("global data again", hot(() => g, 200000), 1400000);
        delete globalThis.g;
        check("global deleted", hot(() => typeof g === "undefined" ? 2 : 0, 200000), 400000);
        globalThis.g = 9;
        check("global recreated", hot(() => g, 200000), 1800000);
    "##;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(cx, script);
    });
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn inline_bump_allocation_shapes_and_gc() {
    // Inline bump allocation (object/array/closure/scope/flat-string)
    // must produce objects indistinguishable from interpreter-created
    // ones across collections: prototype identity, shape transitions,
    // lazy closure length/name, scope capture, dense array growth,
    // and concat results. Stats mode disables the fast path, so run
    // with stats off, plus GC-stress and a small heap so regions are
    // carved, invalidated, and re-carved repeatedly.
    let script = r##"
        function check(name, got, want) {
            if (!Object.is(got, want)) throw Error(name + ": got " + got + " want " + want);
        }
        function churn(n) {
            let s = 0;
            const keep = [];
            for (let i = 0; i < n; i++) {
                const o = { x: i, y: i + 1 };
                const a = [i, i + 1, i + 2];
                const f = (v) => v + i;
                const k = "k" + i;
                s += o.x + o.y + a[0] + a[2] + f(1) + k.length;
                if (Object.getPrototypeOf(o) !== Object.prototype) throw Error("obj proto");
                if (Object.getPrototypeOf(a) !== Array.prototype) throw Error("arr proto");
                if (i % 1000 === 0) keep.push(o, a, f);
            }
            for (let i = 0; i < keep.length; i += 3) {
                s += keep[i].x + keep[i + 1][1] + keep[i + 2](0);
            }
            return s;
        }
        check("churn", churn(60000), churn(60000));
        function shapes(n) {
            let s = 0;
            for (let i = 0; i < n; i++) {
                const o = { a: i };
                o.b = i + 1;
                delete o.a;
                const e = {};
                e.z = i;
                const arr = [1, 2, 3];
                arr.push(4);
                const named = function namedFn(p, q) { return p + q + i; };
                s += o.b + e.z + arr.length + arr[3] + named(1, 2)
                    + named.length + (named.name === "namedFn" ? 1 : 0);
                if (Object.getPrototypeOf(named) !== Function.prototype) {
                    throw Error("closure proto");
                }
            }
            return s;
        }
        shapes(30000);
        function scopes(n) {
            const fs = [];
            for (let i = 0; i < n; i++) {
                const v = i * 3;
                fs.push(() => v);
            }
            let s = 0;
            for (let i = 0; i < n; i++) s += fs[i]();
            return s;
        }
        check("scopes", scopes(5000), 3 * (4999 * 5000 / 2));
        function concat(n) {
            let s = 0;
            for (let i = -n; i < n; i++) {
                const a = "x" + i;
                const b = i + "y";
                if (a !== "x" + i || b !== i + "y") throw Error("concat " + a + " " + b);
                s += a.length + b.length;
            }
            return s;
        }
        concat(30000);
        function retain(n) {
            const arr = new Array(n);
            for (let i = 0; i < n; i++) arr[i] = { v: i, w: [i, i + 1] };
            let s = 0;
            for (let i = 0; i < n; i++) s += arr[i].v + arr[i].w[1];
            return s;
        }
        retain(8000);
    "##;
    run(script, false, false);
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(cx, script);
    });
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .min_heap_size(4 * 1024 * 1024)
            .max_heap_size(4 * 1024 * 1024),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn elements_kind_lattice() {
    // PACKED_SMI -> PACKED_DOUBLE -> PACKED_ELEMENTS one-way
    // transitions with holes, -0/NaN, length/species/frozen
    // semantics, kernel fast paths (default sort, reverse, search,
    // join, fill, copyWithin), and GC tracing that must not treat
    // numeric slots as pointers. Run interp, JIT, and JIT GC-stress.
    let script = r##"
        function check(name, cond) {
            if (!cond) throw Error("elements kind: " + name);
        }
        function eqArr(name, a, b) {
            check(name + " length", a.length === b.length);
            for (let i = 0; i < b.length; i++) {
                check(name + " has " + i, (i in a) === (i in b));
                if (i in b) check(name + " [" + i + "]", Object.is(a[i], b[i]));
            }
        }
        function exercise(n) {
            let s = 0;
            for (let r = 0; r < n; r++) {
                const smi = [];
                for (let i = 0; i < 64; i++) smi.push(i - 32);
                const dbl = smi.map(x => x * 1.5);
                const mixed = dbl.filter(x => x % 3 === 0);
                smi[0] = 0.5; // SMI -> double
                dbl.push("x"); // double -> elements
                s += smi[63] + dbl[64].length + mixed.length;
                const lit = [1, 2, 3, 4, 5, 6, 7, 8];
                for (let i = 0; i < lit.length; i++) lit[i] = lit[i] * 2;
                s += lit[7];
                const dlit = [1.5, 2.5, 3.5];
                dlit[0] = 10;
                s += dlit[0];
            }
            return s;
        }
        check("exercise", exercise(2000) === exercise(2000));

        const a = [1, 2, 3];
        a.push(4); a[0] = -2147483648; a[1] = 2147483647;
        eqArr("smi extremes", a, [-2147483648, 2147483647, 3, 4]);
        a.push(1.5);
        a[2] = 2.0; a.push(-0); a.push(NaN); a.push(Infinity);
        check("double -0", Object.is(a[5], -0));
        check("double NaN", Number.isNaN(a[6]));
        a.push("x");
        eqArr("to elements", a,
            [-2147483648, 2147483647, 2, 4, 1.5, -0, NaN, Infinity, "x"]);

        const h = [1, , 3.5, , 5];
        eqArr("holes", h, [1, , 3.5, , 5]);
        h.length = 8;
        check("grow length", h.length === 8 && h[4] === 5 && !(7 in h));
        h.length = 2;
        eqArr("shrink", h, [1, ,]);
        check("pop hole", [1, ,].pop() === undefined);
        check("includes hole", [,].includes(undefined) === true);
        check("indexOf hole", [,].indexOf(undefined) === -1);
        check("indexOf NaN", [1, NaN].indexOf(NaN) === -1);
        check("includes NaN", [1, NaN].includes(NaN) === true);
        check("indexOf -0", [-0].indexOf(0) === 0);

        const sorted = [10, 9, 80, 100, 2];
        sorted.sort();
        eqArr("sort default", sorted, [10, 100, 2, 80, 9]);
        const dsorted = [1.5, 10.25, 2.5, -0, 0, NaN, Infinity, -Infinity];
        dsorted.sort();
        check("sort double", dsorted.map(String).join("|") ===
            "-Infinity|0|0|1.5|10.25|2.5|Infinity|NaN");
        const hs = [3, , 1, , 2];
        hs.sort();
        check("sort holes", hs[0] === 1 && hs[2] === 3 && !(3 in hs) && !(4 in hs));
        eqArr("toSorted holes", [3, , 1].toSorted(), [1, 3, undefined]);
        const rev = [1, , 3];
        rev.reverse();
        check("reverse holes", rev[0] === 3 && !(1 in rev) && rev[2] === 1);
        eqArr("toReversed holes", [1, , 3].toReversed(), [3, undefined, 1]);
        check("join", [1, , 3.5].join("-") === "1--3.5");
        const filled = [1, 2, 3];
        filled.fill(0.5, 1);
        eqArr("fill transition", filled, [1, 0.5, 0.5]);
        const cw = [1, 2, 3, 4];
        cw.copyWithin(1, 0, 3);
        eqArr("copyWithin", cw, [1, 1, 2, 3]);

        class Sub extends Array {}
        const sub = new Sub(1, 2, 3);
        const mapped = sub.map(x => x * 2);
        check("species", mapped instanceof Sub && mapped[2] === 6);
        const sliced = sub.slice(1);
        check("species slice", sliced instanceof Sub && sliced[0] === 2);

        const frozen = Object.freeze([3, 1, 2]);
        check("frozen indexOf", frozen.indexOf(1) === 1);
        let threw = false;
        try { frozen.sort(); } catch (e) { threw = e instanceof TypeError; }
        check("frozen sort throws", threw);

        const map = new Map();
        map.set(2, "smi");
        check("map integral double key", map.get(2.0) === "smi");
        const dblArr = [2.5, 3.5];
        dblArr[0] = 2;
        check("map key from double array", map.get(dblArr[0]) === "smi");
        check("set -0", new Set([-0]).has(0));

        // Live numeric arrays across allocation churn: GC must skip
        // SMI/double slots and still trace elements-kind pointers.
        const liveSmi = [];
        const liveDbl = [];
        const liveObj = [];
        for (let i = 0; i < 1000; i++) {
            liveSmi.push(i);
            liveDbl.push(i + 0.5);
            liveObj.push({ v: i });
        }
        let churn = 0;
        for (let i = 0; i < 20000; i++) {
            const t = [i, i + 0.5, { v: i }, "s" + i];
            churn += t[0] + t[2].v;
        }
        check("live smi", liveSmi[999] === 999);
        check("live dbl", liveDbl[999] === 999.5);
        check("live obj", liveObj[999].v === 999);
        check("churn", churn > 0);
    "##;
    run(script, false, false);
    run(script, true, false);
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .jit_gc_stress(true),
        |mut cx| {
            eval_checked(cx, script);
        },
    );
}

#[test]
fn string_representation_segmented_sliced_concat_accessor() {
    // Segmented builder (join/concat/replace/String.raw), sliced
    // strings (nested, two-byte, astral, lone surrogates), and
    // concat/sliced accessors (charCodeAt/codePointAt/equals/
    // compare without flattening) must be representation-exact:
    // identity unobservable, aliasing never mutated, surrogate
    // pairs split across segments/slices preserved.
    let script = r##"
        function eq(a, b, what) {
            if (a !== b) throw Error(what + ": " + a + " !== " + b);
        }
        const parent = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
        const slice = parent.slice(10, 49);
        eq(slice, "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLM", "slice");
        eq(slice.slice(5, 30), "fghijklmnopqrstuvwxyzABCD", "nested slice");
        eq(slice.charCodeAt(0), 97, "slice charCodeAt");
        eq(slice[38], "M", "slice index");
        const uni = "αβγδεζηθικλμνξοπρστυφχψωαβγδεζηθικλμνξοπρστυφχψω";
        eq(uni.slice(5, 35), uni.substring(5, 35), "two-byte slice");
        const astral = "a😀b😀c😀d😀e😀f😀g😀h😀i😀j😀k😀l😀m😀n😀o😀p";
        const astralSlice = astral.slice(4, 34);
        eq(astralSlice.codePointAt(0), 0x1F600, "astral slice codePointAt");
        eq(astralSlice.charCodeAt(1), 0xDE00, "low surrogate unit");
        const lone = "\uD800x\uDC00y\uD800\uD800z0123456789abcdefghij";
        eq(lone.slice(0, 20), lone.substring(0, 20), "lone surrogate slice");
        eq(("\uD83D" + "\uDE00" + "0123456789abcdefghij").codePointAt(0),
           0x1F600, "surrogate pair across segments");

        let rope = "";
        for (let i = 0; i < 50; i++) rope += "Hello user123, age 42, from Tokyo! #7\n";
        let rope2 = "";
        for (let i = 0; i < 50; i++) rope2 += "Hello user123, age 42, from Tokyo! #7\n";
        eq(rope.length, 1900, "rope length");
        eq(rope.charCodeAt(1000), 51, "rope charCodeAt");
        eq(rope === rope2, true, "rope equals");
        eq(rope < rope2, false, "rope compare");
        eq((rope + "x") > rope, true, "rope compare prefix");
        eq(rope.startsWith("Hello user123"), true, "rope startsWith");
        eq(rope.endsWith("#7\n"), true, "rope endsWith");
        eq(slice.includes("xyzABC"), true, "slice includes");

        let s = "start-0123456789-abcdefghij";
        const alias = s;
        s += "-more-and-more-and-more";
        eq(alias, "start-0123456789-abcdefghij", "alias unchanged");
        let t = slice;
        const tAlias = t;
        t += "XYZ";
        eq(tAlias.length, 39, "slice alias unchanged");

        eq(["THE", "QUICK", "BROWN"].join("-"), "THE-QUICK-BROWN", "join");
        eq([1, 2.5, true, null, undefined, "x"].join(","), "1,2.5,true,,,x", "join mixed");
        eq(["αβ", "γδ", "😀"].join("-"), "αβ-γδ-😀", "join two-byte");
        eq([, ,].join("-"), "-", "join holes");
        eq("a".concat("b", "c", 1, true), "abc1true", "String.concat");
        eq("hello world hello".replace(/hello/g, "bye"), "bye world bye", "replace");
        eq("hello world hello".replaceAll("hello", "bye"), "bye world bye", "replaceAll");
        eq("αβγ αβγ".replace(/α/g, "Ω"), "Ωβγ Ωβγ", "replace two-byte");
        eq(String.raw`a\n${1 + 1}b`, "a\\n2b", "String.raw");
        eq("   padded string here   ".trim(), "padded string here", "trim");
        eq("ab".repeat(10), "abababababababababab", "repeat");
        eq(slice.toUpperCase(), "ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLM", "upper slice");

        const m = new Map();
        m.set(slice, 1);
        m.set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLM", 2);
        eq(m.size, 1, "map sliced key");
        const handlers = {};
        handlers[slice] = 99;
        eq(handlers["abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLM"], 99, "sliced property key");

        // Hot template/join/string loops so the JIT paths
        // (chain flat accumulator, join/replace builders) run.
        function kernel(n) {
            let out = 0;
            for (let k = 0; k < n; k++) {
                const user = { name: "user" + k, age: 20 + (k % 50), city: "Tokyo" };
                let acc = "";
                for (let i = 0; i < 50; i++) {
                    acc += `Hello ${user.name}, age ${user.age + i}, from ${user.city}! #${i}\n`;
                }
                const words = acc.split("\n")[0].split(" ");
                out += acc.length + words.join("-").length
                    + acc.replace(/Hello/g, "Hi").length
                    + slice.length + rope.charCodeAt(k % 1900);
            }
            return out;
        }
        const expected = kernel(200);
        if (!(expected > 0)) throw Error("kernel");
        globalThis.readAfterGc = () => {
            if (slice !== "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLM") return 0;
            if (rope.length !== 1900 || kernel(5) <= 0) return 0;
            return 7;
        };
    "##;
    run(script, false, false);
    run(script, true, false);
    run(script, true, true);
}

#[test]
fn jit_feedback_vector_profitability_admission() {
    // Feedback-vector admission (work-weighted thresholds,
    // call-signature/arg-rep/shape/branch feedback) and
    // measured-profitability trials (sampled segment cost,
    // demotion with exponential re-trial, short-suppression
    // lift only on a measured win) must be semantics-neutral
    // across hot short leaves, getters/setters, conversion and
    // argc variation, branchy bodies, builtin-call loops, and
    // many cold functions.
    let script = r##"
        function eq(a, b, what) {
            if (a !== b) throw Error(what + ": " + a + " !== " + b);
        }
        // Megamorphic short leaves (short-exit suppression and
        // trial demotion territory).
        const oo = { a: 3, b: 5, c: 7 };
        const leaves = [
            o => o.a + o.b + o.c, o => o.a * o.b - o.c,
            o => o.c + o.a * 2, o => o.b ^ o.c,
            o => o.a - o.b + o.c, o => o.c * o.a + o.b,
        ];
        let s = 0;
        for (let i = 0; i < 200000; i++) s += leaves[i % 6](oo);
        eq(s, 2300000, "megamorphic leaves");
        // Hot getter/setter through the builtin boundary.
        const go = { _x: 3, get x() { return this._x * 2 + 1; },
                     set x(v) { this._x = v; } };
        s = 0;
        for (let i = 0; i < 200000; i++) { go.x = i % 97; s += go.x; }
        eq(s, 200000 * 0 + (() => { let t = 0;
            for (let i = 0; i < 200000; i++) t += (i % 97) * 2 + 1;
            return t; })(), "getter setter");
        // Conversion variation: numeric then string arguments.
        function conv(x) { return x + 1; }
        s = 0;
        for (let i = 0; i < 100000; i++) s += conv(i & 255);
        eq(conv("5"), "51", "conversion string");
        eq(conv(5), 6, "conversion number");
        // Argc variation and rest.
        function argc(a, b) { return (a || 0) + (b || 0) + arguments.length; }
        s = 0;
        for (let i = 0; i < 50000; i++) {
            s += argc(i) + argc(i, 2) + argc(i, 2, 3);
        }
        if (!(s > 0)) throw Error("argc variation");
        // Branchy body, unpredictable-ish mix.
        function branchy(x) {
            if (x > 128) return x * 2;
            if (x < 64) return x - 1;
            return x ^ 7;
        }
        s = 0;
        let x = 12345;
        for (let i = 0; i < 200000; i++) {
            x = (x * 1103515245 + 12345) & 0x7fffffff;
            s += branchy(x & 255);
        }
        if (!(s > 0)) throw Error("branchy");
        // Loop with a builtin call per iteration (segment cost
        // dominated by the helper).
        s = 0;
        for (let i = 0; i < 200000; i++) { s += Math.imul(i, 3); s ^= s >> 2; }
        if (s === 0) throw Error("builtin loop");
        // Recursion through the trial machinery.
        function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
        eq(fib(20), 6765, "fib");
        // Many cold functions: compile funding must not change
        // results when bodies run only a few times each.
        s = 0;
        const cold = [];
        for (let i = 0; i < 200; i++) {
            cold.push(new Function("x",
                "let a=x+1,b=a*2,c=b-3,d=c^5,e=d+7,f=e*3,g=f-1,h=g^9;" +
                "return h+a+b+c+d+e+f+g;"));
        }
        for (const f of cold) for (let i = 0; i < 20; i++) s += f(i);
        if (!(s > 0)) throw Error("cold functions");
        // Shape variation on a method receiver.
        function mk(v, extra) {
            const o = { v, m(x) { return this.v + x * 2; } };
            if (extra) o.extra = extra;
            return o;
        }
        const objs = [mk(1), mk(2, 1), mk(3), mk(4, 2), mk(5), mk(6, 3)];
        s = 0;
        for (let i = 0; i < 200000; i++) s += objs[i % 6].m(i & 255);
        if (!(s > 0)) throw Error("shape variation");
        // Callback through a builtin with thisArg.
        const arr = Array.from({ length: 100 }, (_, i) => i);
        s = 0;
        const ctx = { k: 2 };
        for (let r = 0; r < 2000; r++) {
            arr.forEach(function (v) { s += v * this.k; }, ctx);
        }
        eq(s, 2000 * 2 * 4950, "forEach thisArg");
        globalThis.readAfterGc = () => 7;
    "##;
    run(script, false, false);
    run(script, true, false);
    run(script, true, true);
}

#[test]
fn builtin_plan_get_does_not_pop_array() {
    // Stats disable inline plan recording. Exercise a non-Map receiver
    // whose own get must take the generic path even after warmup.
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |cx| {
        eval_checked(
            cx,
            r#"
            const read = a => a.get("k");
            function warm(a) {
                let result;
                for (let i = 0; i < 2000; i++) result = read(a);
                return result;
            }
            const array = [11, 22, 33];
            array.get = () => 77;
            const result = warm(array);
            if (result !== 77) throw Error("wrong result " + result);
            if (array.length !== 3 || array[0] !== 11 || array[1] !== 22 || array[2] !== 33)
                throw Error("array changed");
            "#,
        );
    });
}

#[test]
fn dynamic_store_miss_inside_nested_dispatch_is_not_dropped() {
    // Regression (V8 Web Tooling Benchmark prepack/lebab): a
    // dynamic string-key store whose transition needs external
    // array growth misses to the effectful helper. When the
    // segment runs inside a nested dispatch (constructor reached
    // through a call helper from an OSR-compiled caller loop),
    // the helper returns PreflightMiss without executing; the
    // StoreMiss exit must retry at the store pc instead of
    // resuming at the successor, or the store is silently lost.
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |cx| {
        eval_checked(
            cx,
            r#"
            const names = ["a","b","c","d","e","f","g","h"];
            class C {
                constructor() { this.setup(); }
                setup() {
                    for (let p of names) this[p + "_binding"] = p;
                }
            }
            let s = 0;
            for (let i = 0; i < 200; i++) {
                const o = new C();
                if (Object.keys(o).length !== 8)
                    throw Error("keys " + i + " " + Object.keys(o).join(","));
                if (o.e_binding !== "e" || o.h_binding !== "h")
                    throw Error("values " + i);
                s += Object.keys(o).length;
            }
            if (s !== 1600) throw Error("sum " + s);
            "#,
        );
    });
}

#[test]
fn primitive_ic_entry_does_not_match_prototype_object_receiver() {
    // Regression: a GetNamedProperty site that sees number/bool
    // primitives fills primitive-receiver IC entries (location
    // bit 31) whose shape is Number.prototype's /
    // Boolean.prototype's. Once the site is polymorphic, the
    // object IC walk must skip those entries: the prototype
    // object itself matches shape+key, but the entry's proto
    // field holds method value bits, not a holder object, so
    // the walk returned the method function's shape pointer
    // bits as a Value (silent wrong result / type confusion).
    // GC-stress variant included: collections clear and refill
    // the IC, which is when the bad reads recurred.
    for gc_stress in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(false)
                .jit_gc_stress(gc_stress),
            |cx| {
                eval_checked(
                    cx,
                    r#"
                    function get(o) { return o.toString; }
                    const objs = [
                        { toString: 1 },
                        { toString: 2, x: 1 },
                        { toString: 3, x: 1, y: 2 },
                    ];
                    let bad = 0;
                    for (let i = 0; i < 5000; i++) {
                        if (get(i * 1.5) !== Number.prototype.toString) bad++;
                        if (get(objs[i % 3]) !== (i % 3) + 1) bad++;
                        if (get(Number.prototype) !== Number.prototype.toString) bad++;
                        if (get(true) !== Boolean.prototype.toString) bad++;
                        if (get(Boolean.prototype) !== Boolean.prototype.toString) bad++;
                        // Allocation churn so GC-stress refills the IC.
                        const churn = { a: i, b: [i, i + 1] };
                        if (churn.b[1] !== i + 1) bad++;
                    }
                    if (bad !== 0) throw Error("bad " + bad);
                    "#,
                );
            },
        );
    }
}

#[test]
fn evicted_bodies_do_not_thrash_recompile() {
    // Regression (code-cache thrash): with far more warm
    // functions than cache slots, evicted bodies used to
    // recompile after only a few dozen extra calls -- and the
    // resident check trusted the saturating bloom filter, so
    // re-earn was often skipped entirely. Recompilation must
    // now cost orders of magnitude more calls than first
    // admission, persisted in feedback across eviction.
    const CHILD: &str = "BRIMSTONE_TEST_THRASH_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rust::jit::evicted_bodies_do_not_thrash_recompile",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("BRIMSTONE_JIT_CACHE_LIMIT", "8")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "thrash child failed: {stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"), "child test did not run: {stdout}\n{stderr}");
        return;
    }
    let mut script = String::new();
    for index in 0..48 {
        script.push_str(&format!(
            "function f{index}(x) {{ let a = x + {index}; a = a * 3 - x; a = a + (a >> 1); return a - {index}; }}\n"
        ));
    }
    script.push_str("const fns = [");
    for index in 0..48 {
        script.push_str(&format!("f{index},"));
    }
    script.push_str(
        r#"];
        let sum = 0;
        for (let round = 0; round < 300; round++) {
            for (let i = 0; i < fns.length; i++) sum += fns[i](round);
        }
        let expected = 0;
        for (let round = 0; round < 300; round++) {
            for (let i = 0; i < 48; i++) {
                let a = round + i; a = a * 3 - round; a = a + (a >> 1);
                expected += a - i;
            }
        }
        if (sum !== expected) throw Error("sum " + sum + " != " + expected);
        "#,
    );
    let stats = run(&script, true, false);
    assert!(stats.cache_evictions > 0, "no eviction happened: {stats:?}");
    assert!(stats.native_entries > 0, "optimized path never ran: {stats:?}");
    assert!(stats.compilations <= 96, "evicted bodies recompiled thrashily: {stats:?}");
}

#[test]
fn builtin_call_site_switches_between_cached_and_uncached_builtins() {
    // One call site alternates between builtins with a dedicated
    // helper, builtins without one, a fused method and a JS function.
    // Helper selection must follow the callee of each call, including
    // coercion and the exceptions of the generic path.
    for gc_stress in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(false)
                .jit_gc_stress(gc_stress),
            |cx| {
                eval_checked(
                    cx,
                    r#"
                    const receiver = {
                        floor: Math.floor, sqrt: Math.sqrt, max: Math.max,
                        isArray: Array.isArray, own: x => x + 1,
                        text: String.fromCharCode, parse: parseInt,
                    };
                    const names = Object.keys(receiver);
                    const expected = [16, 4, 16, false, 17, "\u0010", 16];
                    let bad = 0;
                    for (let i = 0; i < 4000; i++) {
                        const k = i % names.length;
                        if (receiver[names[k]](16) !== expected[k]) bad++;
                    }
                    const text = "hello world";
                    const list = [1, 2, 3, 4];
                    let coerced = 0, thrown = 0;
                    const box = { valueOf() { coerced++; return 9; } };
                    for (let i = 0; i < 2000; i++) {
                        if (text.indexOf("world") !== 6) bad++;
                        if (text.replace("l", "L") !== "heLlo world") bad++;
                        if (text.replace(/l+/, "L") !== "heLo world") bad++;
                        if (list.includes(3) !== true || list.indexOf(9) !== -1) bad++;
                        if (list.map(x => x * 2).join("-") !== "2-4-6-8") bad++;
                        if (Math.sqrt(box) !== 3 || Math.floor(box) !== 9) bad++;
                        try { Math.sqrt(1n); } catch (e) { if (e instanceof TypeError) thrown++; }
                    }
                    if (coerced !== 4000 || thrown !== 2000) bad++;
                    // More prototype-read sites than one IC group holds.
                    function Wide() {}
                    let body = "0";
                    for (let i = 0; i < 80; i++) {
                        Wide.prototype["m" + i] = i;
                        body += "+o.m" + i;
                    }
                    const read = new Function("o", "n",
                        "let s=0;for(let i=0;i<n;i++)s+=" + body + ";return s");
                    if (read(new Wide, 500) !== 3160 * 500) bad++;
                    Wide.prototype.m0 = 1;
                    if (read(new Wide, 500) !== 3161 * 500) bad++;
                    if (bad !== 0) throw Error("bad " + bad);
                    "#,
                );
            },
        );
    }
}

#[test]
fn typed_array_elements_and_length() {
    // Element values are checked against DataView, which converts through
    // the generic runtime functions.
    for (gc_stress, stats) in [(false, false), (true, false), (false, true)] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(stats)
                .jit_gc_stress(gc_stress),
            |cx| {
                eval_checked(cx, include_str!("../../jit-bench/micro/typed_array_correct.js"));
            },
        );
    }
}

#[test]
fn builtin_operations_match_generic_calls() {
    // Every hot call is compared with Reflect.apply, which always runs
    // the generic builtin. The small heap collects inside the allocating
    // operations, so segments have to leave after them.
    for (gc_stress, stats, heap) in [
        (false, false, None),
        (true, false, None),
        (false, true, None),
        (false, false, Some(8 * 1024 * 1024)),
    ] {
        let mut options = OptionsBuilder::new()
            .jit(true)
            .jit_stats(stats)
            .jit_gc_stress(gc_stress);
        if let Some(size) = heap {
            options = options.min_heap_size(size).max_heap_size(size);
        }
        with_test_context(options, |cx| {
            eval_checked(cx, include_str!("../../jit-bench/micro/builtin_op_correct.js"));
        });
    }
}

#[test]
fn dense_loop_recompiles_for_typed_arrays() {
    // The loop register cache assumes a dense array. A typed array fails
    // that guard at the loop head, which must not leave the loop to the
    // interpreter for good, and dense arrays must keep working after it.
    for gc_stress in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(false)
                .jit_gc_stress(gc_stress),
            |cx| {
                eval_checked(
                    cx,
                    r#"
                    function sum(a) { let s = 0; for (let i = 0; i < a.length; i++) s += a[i]; return s; }
                    const dense = [], typed = new Uint8Array(1000), doubles = new Float64Array(1000);
                    for (let i = 0; i < 1000; i++) { dense[i] = i; typed[i] = i; doubles[i] = i / 2; }
                    let bytes = 0; for (let i = 0; i < 1000; i++) bytes += i & 255;
                    function check(a, want) { if (sum(a) !== want) throw Error("sum " + sum(a) + " " + want); }
                    for (let i = 0; i < 40; i++) check(dense, 499500);
                    for (let i = 0; i < 40; i++) check(typed, bytes);
                    for (let i = 0; i < 40; i++) { check(dense, 499500); check(typed, bytes); check(doubles, 249750); }
                    dense[10] = "x";
                    if (sum(dense) !== "45x" + dense.slice(11).join("")) throw Error("string element");
                    "#,
                );
            },
        );
    }
}

#[test]
fn reflective_calls_and_getters_inline() {
    // f.call, f.apply and getters expand the target at the site. Covers
    // sloppy receivers, holes, redefined getters and changing targets.
    for gc_stress in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(false)
                .jit_gc_stress(gc_stress),
            |cx| {
                eval_checked(
                    cx,
                    include_str!("../../jit-bench/micro/reflective_getter_correct.js"),
                );
            },
        );
    }
}

#[test]
fn lazy_closures_cache_inherited_properties() {
    for gc_stress in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(false)
                .jit_gc_stress(gc_stress),
            |cx| {
                eval_checked(
                    cx,
                    include_str!("../../jit-bench/micro/lazy_closure_inherited_correct.js"),
                );
            },
        );
    }
}

fn run_with_small_heap(stats: bool, script: &str) {
    let size = 4 * 1024 * 1024;
    let options = OptionsBuilder::new()
        .jit(true)
        .jit_stats(stats)
        .min_heap_size(size)
        .max_heap_size(size);
    with_test_context(options, |cx| eval_checked(cx, script));
}

// Global property and shape addresses patched into a running body are stale
// after a collection. The 4MB heap makes every allocating helper collect
// inside native segments, so the body has to exit after each of them.
const GC_EXIT: &str = include_str!("../../jit-bench/micro/gc_exit_correct.js");

#[test]
fn segments_exit_after_a_helper_collects() {
    run_with_small_heap(false, GC_EXIT);
}

#[test]
fn segments_exit_after_a_helper_collects_stats() {
    // Stats mode patches no addresses, but reads elements through a separate
    // code path that has to accept the status of a helper that collected.
    run_with_small_heap(true, GC_EXIT);
}

#[test]
fn stale_shape_guard_does_not_match_another_shape() {
    run_with_small_heap(false, include_str!("../../jit-bench/micro/gc_swapped_shapes_correct.js"));
}

#[test]
fn private_elements_and_instanceof_preserve_semantics() {
    // Class copies with their own private names, stamped objects, brand
    // checks, accessors, changed prototypes and custom hasInstance.
    for gc_stress in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(false)
                .jit_gc_stress(gc_stress),
            |cx| {
                eval_checked(
                    cx,
                    include_str!("../../jit-bench/micro/private_instanceof_correct.js"),
                );
            },
        );
    }
}

#[test]
fn native_regexp_matches_the_interpreter() {
    // Fixed and random patterns, cold against hot. The low step budget makes
    // many of the random matches fail, which has to happen in both.
    for (gc_stress, max_steps) in [(false, 10_000_000), (true, 1_000_000), (false, 200_000)] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(false)
                .jit_gc_stress(gc_stress)
                .max_regex_steps(max_steps),
            |cx| {
                eval_checked(cx, include_str!("../../jit-bench/micro/regexp_native_correct.js"));
            },
        );
    }
}

#[test]
fn native_regexp_keeps_the_step_budget() {
    // Every length around the point where the budget runs out behaves the same
    // before and after compilation.
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .max_regex_steps(3000),
        |cx| {
            eval_checked(
                cx,
                r#"
                function run(re, s) { try { return String(re.exec(s)); } catch (e) { return e.name; } }
                let errors = 0, results = 0;
                for (const source of ["^(a+)+$", "(a|b)*c", "(?:a?){12}b", "[ab]+x|a*b*y"]) {
                    for (let n = 1; n < 600; n = n < 24 ? n + 1 : n + 37) {
                        const re = new RegExp(source), s = "a".repeat(n) + "!", cold = run(re, s);
                        cold === "RangeError" ? errors++ : results++;
                        for (let i = 0; i < 60; i++) {
                            const hot = run(re, s);
                            if (hot !== cold) throw Error(source + " " + n + " " + cold + " " + hot);
                        }
                    }
                }
                if (errors < 10 || results < 10) throw Error(errors + " " + results);
                "#,
            );
        },
    );
}

#[test]
fn regexp_errors_dropped_by_helpers_are_thrown_by_the_interpreter() {
    // A helper that runs out of its step budget creates an error, drops it and
    // lets the interpreter throw it. Linked calls leave the published PC in
    // another function, which the stack trace of the dropped error must accept.
    with_test_context(
        OptionsBuilder::new()
            .jit(true)
            .jit_stats(false)
            .max_regex_steps(3000),
        |cx| {
            eval_checked(
                cx,
                r#"
                const operations = [(re, s) => re.exec(s), (re, s) => re.test(s), (re, s) => s.replace(re, "x"), (re, s) => s.search(re), (re, s) => s.match(re)];
                function pad(a, b, c) { let x = a + b * c; x = x * 2 + a; return x - b; }
                function call(operation, re, s) { try { return String(operation(re, s)); } catch (e) { return e.name + e.stack.includes("call"); } }
                let errors = 0;
                for (const source of ["^(a+)+$", "(a|b)*c"]) for (const operation of operations) for (const n of [3, 200]) {
                    const re = new RegExp(source), s = "a".repeat(n) + "!", cold = call(operation, re, s);
                    for (let i = 0; i < 150; i++) {
                        pad(i, 1, 2);
                        const hot = call(operation, re, s);
                        if (hot !== cold) throw Error(source + " " + n + " " + cold + " " + hot);
                    }
                    if (cold === "RangeErrortrue") errors++;
                    else if (n === 200) throw Error(cold);
                }
                if (errors !== 10) throw Error(String(errors));
                "#,
            );
        },
    );
}

#[test]
fn short_osr_burst_defers_new_bodies_and_recovers() {
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        // No outer loop. Each function is new and can only enter via OSR.
        let once = r#"
            if (new Function("let s=0;for(let i=0;i<50;i++)s+=i;return s;")() !== 1225)
                throw Error("short loop");
        "#;
        eval_checked(cx, &once.repeat(48));
        let burst = cx.vm().jit_stats().compilations;
        assert!((1..48).contains(&burst), "compiled {burst} short bodies");

        // A long first slice pays for itself and restores normal admission.
        eval_checked(
            cx,
            r#"
            if (new Function("let s=0;for(let i=0;i<10000;i++)s+=i;return s;")() !== 49995000)
                throw Error("long loop");
        "#,
        );
        let after_long = cx.vm().jit_stats().compilations;
        assert!(after_long > burst);
        eval_checked(cx, once);
        assert!(cx.vm().jit_stats().compilations > after_long);
    });
}
#[test]
fn set_add_growth_tombstones_and_map_zero_keys() {
    let script = r##"
        function check(cond, name) { if (!cond) throw Error(name); }
        function test() {
            const m = new Map();
            const s = new Set();
            // Keep the -0 insertion on the same hot sites as the integer keys.
            for (let i = 0; i < 512; i++) {
                const key = i === 300 ? -0 : i + 1;
                if (s.add(key) !== s || m.set(key, i) !== m) throw Error("receiver");
            }
            for (const key of s) if (key === 0) check(1 / key === Infinity, "Set -0");
            for (const key of m.keys()) if (key === 0) check(1 / key === Infinity, "Map -0");
            s.add(+0);
            m.set(+0, 999);
            m.set(NaN, 3);
            m.set(NaN, 4);
            check(m.size === 513 && m.get(0) === 999 && m.get(NaN) === 4, "map duplicates");
            // Deletions leave tombstones behind. The next insertion can require growth.
            for (let i = 1; i <= 256; i++) check(s.delete(i), "delete");
            for (let i = 513; i <= 1024; i++) {
                s.add(i);
                s.add(i);
            }
            s.add(NaN);
            s.add(NaN);
            check(s.size === 769, "set duplicates");
            let next = 257;
            for (const key of s) {
                const expected = next === 301 ? 0 : next === 1025 ? NaN : next;
                check(Object.is(key, expected), "iteration order");
                next++;
            }
            check(next === 1026, "iteration length");
        }
        test();
    "##;
    run(script, false, false);
    for stress in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(false)
                .jit_gc_stress(stress),
            |cx| eval_checked(cx, script),
        );
    }
}

#[test]
fn short_receiver_predicate_preserves_coercions_and_short_circuiting() {
    let script = include_str!("../../jit-bench/micro/predicate_correct.js");
    run(script, false, false);
    // Stats disable speculative inlining, so use the production path here.
    for stress in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(false)
                .jit_gc_stress(stress),
            |cx| eval_checked(cx, script),
        );
    }
    // Integrated-only shapes: known-double operand must miss (not
    // compare delayed-double payload bits), and a side-effecting
    // body must not plan (no double-run on coercion miss).
    let extra = r#"
        function Box(x) { this.x = x; }
        Box.prototype.halfZero = function () { return (this.x / 2) == 0; };
        Box.prototype.bumpEq = function () { this.y = (this.y | 0) + 1; return this.x == 0; };
        let s = 0;
        const boxes = [new Box(0), new Box(2), new Box("0"), new Box(0.5)];
        for (let i = 0; i < 4000; i++) {
            const b = boxes[i & 3];
            if (b.halfZero()) s++;
            if (b.bumpEq()) s += 10;
        }
        // halfZero true for x=0 and x="0" (coerced): 2000.
        // bumpEq true for x=0 and x="0": 2000 * 10.
        if (s !== 22000) throw Error("smi-eq extra " + s);
        for (const b of boxes) if ((b.y | 0) !== 1000) throw Error("bump count " + b.y);
    "#;
    run(extra, false, false);
    for stress in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(false)
                .jit_gc_stress(stress),
            |cx| eval_checked(cx, extra),
        );
    }
}

#[test]
fn builtin_bypasses_preserve_semantics() {
    // Proxy bind targets, builtins of another realm, and character access
    // without an argument, interpreted and compiled.
    for (jit, gc_stress) in [(false, false), (true, false), (true, true)] {
        with_test_context(
            OptionsBuilder::new()
                .jit(jit)
                .jit_stats(false)
                .jit_gc_stress(gc_stress)
                .expose_test_262(true),
            |cx| {
                eval_checked(cx, include_str!("../../jit-bench/micro/builtin_bypass_correct.js"));
            },
        );
    }
}

#[test]
fn inline_plans_and_loops_keep_values_and_effects() {
    // Written arguments, single side effects, negative zero, remainders and
    // register-cached loops, warm and after a change of operand type.
    for gc_stress in [false, true] {
        with_test_context(
            OptionsBuilder::new()
                .jit(true)
                .jit_stats(false)
                .jit_gc_stress(gc_stress),
            |cx| {
                eval_checked(cx, include_str!("../../jit-bench/micro/plan_and_loop_correct.js"));
            },
        );
    }
}

#[test]
fn inlined_regexp_literals_respect_overrides() {
    with_test_context(OptionsBuilder::new().jit(true), |cx| {
        eval_checked(cx, include_str!("../../jit-bench/micro/regex_override_correct.js"));
    });
}

/// A script or function compiled as a whole may end in an instruction without
/// operands, which the analysis for inlining has to expect.
#[test]
fn inline_analysis_accepts_instructions_without_operands() {
    let script = r#"
        const body = "if (false) { with ({}) name }";
        function run(f) { let r = 0; for (let i = 0; i < 3; i++) r += f() === undefined ? 1 : 0; return r; }
        const f = new Function(body);
        for (let i = 0; i < 2000; i++) if (run(f) !== 3) throw Error('with');
        const direct = { get g() { if (false) { with ({}) name } } };
        for (let i = 0; i < 2000; i++) if (direct.g !== undefined) throw Error('getter');
    "#;
    with_test_context(OptionsBuilder::new().jit(true), |cx| eval_checked(cx, script));
}

/// The inline cache of the first instruction in the first body had the key of a free
/// entry, and kept an address of the old heap.
#[test]
fn first_inline_cache_entry_moves_with_the_heap() {
    with_test_context(OptionsBuilder::new().jit(true), |cx| {
        eval_checked(
            cx,
            r#"
            function first(x) {
                if (typeof x === 'number') { let s = 0; for (let i = 0; i < 3; i++) s += x; return s; }
                return -1;
            }
            function check(value) { if (value !== 21) throw Error('got ' + value); }
        "#,
        );
        // No loop around the calls, which would be compiled before the function.
        let calls = "check(first(7));".repeat(200);
        eval_checked(cx, &calls);
        for type_ in [
            GcType::Grow { alloc_size: None },
            GcType::Normal,
            GcType::Normal,
        ] {
            Heap::run_gc(cx, type_);
            eval_checked(cx, &calls);
        }
    });
}

#[test]
fn calls_after_an_inlined_builtin_collects_return_to_moved_code() {
    // The heap has to be free to grow.
    let options = OptionsBuilder::new().jit(true).min_heap_size(4 << 20);
    with_test_context(options, |cx| {
        eval_checked(cx, include_str!("../../jit-bench/micro/gc_plan_then_call_correct.js"));
    });
}

#[test]
fn matching_reads_slices_in_place() {
    for gc_stress in [false, true] {
        with_test_context(OptionsBuilder::new().jit(true).jit_gc_stress(gc_stress), |cx| {
            eval_checked(cx, include_str!("../../jit-bench/micro/slice_match_correct.js"));
        });
    }
}

#[test]
fn blocks_that_run_late_and_sites_that_wait_for_a_plan() {
    let script = include_str!("../../jit-bench/micro/unused_correct.js");
    // Debug builds need more than the stack of a test thread.
    let run = move || {
        for stress in [false, true] {
            with_test_context(
                OptionsBuilder::new()
                    .jit(true)
                    .jit_stats(false)
                    .jit_gc_stress(stress),
                |cx| eval_checked(cx, script),
            );
        }
    };
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn instanceof_deep_ropes_and_changing_number_types() {
    let script = include_str!("../../jit-bench/micro/instanceof_correct.js");
    // Debug builds need more than the stack of a test thread.
    let run = move || {
        for stress in [false, true] {
            with_test_context(
                OptionsBuilder::new()
                    .jit(true)
                    .jit_stats(false)
                    .jit_gc_stress(stress),
                |cx| eval_checked(cx, script),
            );
        }
    };
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn new_allocation_sites_go_on_with_the_region() {
    // Each site allocates its first object behind the region. What was left of the
    // region must not be lost each time.
    let script = "
        let functions = [];
        for (let i = 0; i < 300; i++) {
            functions.push(new Function('x', `let o = { a${i}: x, b: x }; return o.b + ${i};`));
        }
        let sum = 0;
        for (let r = 0; r < 300; r++) {
            for (let i = 0; i < 300; i++) sum += functions[i](r);
        }
        if (sum !== 26910000) throw new Error(sum);
        // Too large for the region.
        function large() { return [LIST]; }
        for (let i = 0; i < 300; i++) if (large().length !== 3000) throw new Error('length');
    "
    .replace("LIST", &"1,".repeat(3000));
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(false), |mut cx| {
        eval_checked(cx, &script);
        let stats = cx.vm().jit_stats();
        assert!(stats.alloc_slow_fills > 200, "{stats:?}");
        assert!(stats.alloc_region_reserves < 200, "{stats:?}");
    });
}

#[test]
fn functions_that_are_generated_when_called() {
    let script = include_str!("../../jit-bench/micro/lazy_correct.js");
    // Debug builds need more than the stack of a test thread.
    let run = move || {
        for stress in [false, true] {
            with_test_context(
                OptionsBuilder::new()
                    .jit(true)
                    .jit_stats(false)
                    .jit_gc_stress(stress),
                |cx| eval_checked(cx, script),
            );
        }
    };
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn handle_scopes_of_steps() {
    let script = include_str!("../../jit-bench/micro/handles_correct.js");
    // Debug builds need more than the stack of a test thread.
    let run = move || {
        for stress in [false, true] {
            with_test_context(
                OptionsBuilder::new()
                    .jit(true)
                    .jit_stats(false)
                    .jit_gc_stress(stress),
                |cx| eval_checked(cx, script),
            );
        }
    };
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}
