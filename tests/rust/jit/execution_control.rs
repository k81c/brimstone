use brimstone_core::runtime::{
    ExecutionControl, TerminationReason, error::BsError, eval_result::EvalError,
};

use super::*;

#[test]
fn private_host_budget_stops_at_the_same_iteration_as_the_interpreter() {
    let run = |jit| {
        with_test_context(OptionsBuilder::new().jit(jit).jit_stats(jit), |mut cx| {
            eval_checked(
                cx,
                r#"
                const state = { count: 0 };
                function __main__() { return state.count; }
                function fill(s, n) {
                    // A numeric truthiness test avoids the interpreter's
                    // comparison + conditional-jump dispatch fusion.
                    while (n) { s.count = n; --n; }
                }
            "#,
            );
            cx.capture_main().unwrap_or_else(|_| panic!("capture main"));
            // Arm the VM's own control without ever cloning it.
            cx.vm().control().set_dispatch_budget(Some(16384));
            let source = Source::new_for_string(
                "<private budget>",
                Wtf8String::from_str("fill(state, 1000000);"),
            )
            .unwrap();
            assert!(matches!(
                cx.evaluate_script(Rc::new(source)),
                Err(BsError::Eval(EvalError::Terminated))
            ));
            if jit {
                let stats = cx.vm().jit_stats();
                assert!(stats.native_instructions > 1024, "{stats:?}");
            }
            cx.vm().control().set_dispatch_budget(None);
            cx.with_initial_realm_stack_frame(cx.initial_realm_ptr(), |mut cx| {
                let argument = cx.undefined();
                cx.call_main(argument)
            })
            .unwrap_or_else(|_| panic!("call after termination"))
            .as_smi()
        })
    };
    let expected = run(false);
    assert!((1..1000000).contains(&expected));
    assert_eq!(run(true), expected);
}

#[test]
fn termination_inside_a_setter_escapes_native_code_once() {
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            let stores = 0, caught = 0, finalized = 0;
            const receiver = { set value(x) {
                stores++;
                if (x === 200) {
                    for (let j = 0; j < 1000000; ++j) {}
                }
            } };
            function write(n) {
                for (let i = 0; i < n; ++i) receiver.value = i;
            }
        "#,
        );
        let control = ExecutionControl::new(2);
        control.set_dispatch_budget(Some(32768));
        cx.vm().set_control(control.clone());
        let source = Source::new_for_string(
            "<setter stop>",
            Wtf8String::from_str(
                "try { write(300); } catch (e) { caught++; } finally { finalized++; }",
            ),
        )
        .unwrap();
        assert!(matches!(
            cx.evaluate_script(Rc::new(source)),
            Err(BsError::Eval(EvalError::Terminated))
        ));
        assert!(cx.vm().jit_backoff_stats().set_named_property_generic_calls > 0);
        control.set_dispatch_budget(None);
        Heap::run_gc(cx, GcType::Normal);
        eval_checked(cx, "if (stores !== 201 || caught || finalized) throw Error('setter stop');");
    });
}

#[test]
fn linked_native_loop_obeys_host_budget_and_skips_handlers() {
    const CHILD: &str = "BRIMSTONE_TEST_CONTROL_LINK_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "rust::jit::execution_control::linked_native_loop_obeys_host_budget_and_skips_handlers"])
            .env(CHILD, "1")
            .env("BRIMSTONE_JIT_DIRECT_LINK", "wide")
            .env("BRIMSTONE_JIT_FUNCTION_THRESHOLD", "1")
            .env("BRIMSTONE_JIT_FUNCTION_CACHED_ONLY", "0")
            .output().unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    with_test_context(OptionsBuilder::new().jit(true).jit_stats(true), |mut cx| {
        eval_checked(
            cx,
            r#"
            let caught = 0, finalized = 0;
            function step(x) {
                x += 1; x += 2; x += 3; x += 4;
                x -= 1; x -= 2; x -= 3; x -= 4;
                return x + 1;
            }
            function caller(n) {
                let x = 0;
                for (let i = 0; i < n; i++) x = step(x);
                return x;
            }
            for (let i = 0; i < 100; i++) step(i);
            caller(1200);
        "#,
        );
        let before = cx.vm().jit_stats();
        let links = cx.vm().jit_backoff_stats();
        assert!(links.linked_calls > 0, "{links:?}");
        let control = ExecutionControl::new(1);
        control.set_dispatch_budget(Some(20_000));
        cx.vm().set_control(control.clone());
        let source = Rc::new(
            Source::new_for_string(
                "<control test>",
                Wtf8String::from_str(
                    "try { caller(100000000); } catch (e) { caught++; } finally { finalized++; }",
                ),
            )
            .unwrap(),
        );
        assert!(matches!(cx.evaluate_script(source), Err(BsError::Eval(EvalError::Terminated))));
        assert_eq!(control.termination_reason(), TerminationReason::BudgetExceeded);
        let after = cx.vm().jit_stats();
        assert!(after.native_instructions > before.native_instructions, "{before:?} {after:?}");
        assert!(cx.vm().jit_backoff_stats().linked_calls > links.linked_calls);
        control.set_dispatch_budget(None);
        Heap::run_gc(cx, GcType::Normal);
        eval_checked(
            cx,
            "if (caught !== 0 || finalized !== 0) throw Error('termination handler ran');",
        );
    });
}

/// The work of a loop that never ends, in iterations, until a budget of `budget` stops it.
fn iterations_until_stop(jit: bool, body: &str, budget: u64) -> i32 {
    with_test_context(OptionsBuilder::new().jit(jit), |mut cx| {
        eval_checked(
            cx,
            &format!(
                r#"
                const state = {{ count: 0, sum: 0, text: "", plain: 7, v: 0, w: 0 }};
                const source = {{
                    set stored(x) {{ state.v = x; }},
                    get direct() {{ return state.plain; }},
                    get storing() {{
                        // A loop, so that it is not expanded at its caller.
                        let t = 0;
                        for (let i = 2; i; i--) t += i;
                        this.stored = t;
                        return t;
                    }},
                }};
                const array = [1, 2, 3, 4];
                class Hidden {{
                    get #tagged() {{ return this.tag + this.plain; }}
                    get plain() {{ return 1; }}
                    get tag() {{ state.v = 1; return 2; }}
                    read() {{ let a = 1, b = 2; a = this.#tagged; source.stored = a; a = a ^ b; return a ^ b; }}
                }}
                const hidden = new Hidden();
                class Point {{ constructor(x) {{ this.x = x; }} get twice() {{ return this.x * 2; }} }}
                function add(a, b) {{ return a + b; }}
                function __main__() {{ return state.count; }}
                // A numeric truthiness test avoids the interpreter's comparison +
                // conditional-jump dispatch fusion.
                function spin(n) {{
                    let a = 1, b = 2, c = 3;
                    while (n) {{ state.count = n; {body} --n; }}
                }}
                for (let i = 0; i < 50; i++) spin(2000);
                "#
            ),
        );
        cx.capture_main().unwrap_or_else(|_| panic!("capture main"));
        let control = ExecutionControl::new(1);
        control.set_dispatch_budget(Some(budget));
        cx.vm().set_control(control.clone());
        let source =
            Source::new_for_string("<stop>", Wtf8String::from_str("spin(100000000);")).unwrap();
        assert!(matches!(
            cx.evaluate_script(Rc::new(source)),
            Err(BsError::Eval(EvalError::Terminated))
        ));
        assert_eq!(control.termination_reason(), TerminationReason::BudgetExceeded);
        control.set_dispatch_budget(None);
        let count = cx
            .with_initial_realm_stack_frame(cx.initial_realm_ptr(), |mut cx| {
                let argument = cx.undefined();
                cx.call_main(argument)
            })
            .unwrap_or_else(|_| panic!("call after termination"))
            .as_smi();
        100000000 - count
    })
}

#[test]
fn native_code_stops_within_an_interval_of_the_interpreter() {
    const INTERVALS: u64 = 64;
    let pure = "a = b ^ c; b = c ^ a; c = a ^ b; a = b ^ c; b = c ^ a; c = a ^ b;";
    for body in [
        "",
        pure,
        "state.v = state.plain; state.w = state.v; state.v = array[1]; array[2] = state.w;",
        "state.v = source.direct; state.w = state.v;",
        // The getter has a helper account for its work, and then so does the store after it.
        "source.stored = source.storing; PURE",
        "a = source.storing; PURE source.stored = a;",
        "a = new Point(n & 7).twice; PURE",
        "a = hidden.read(); PURE source.stored = a;",
        "a = add(b, c); PURE b = add(a, c) & 15;",
        "state.v = 'x' + (n & 1); a = state.v === 'x1'; PURE",
        "state.v = (n & 7) * 0.5; a = state.v < 2; PURE",
        "for (const x of array) state.v = x; PURE",
    ] {
        let body = body.replace("PURE", pure);
        let budget = INTERVALS * 2048;
        let expected = iterations_until_stop(false, &body, budget);
        let actual = iterations_until_stop(true, &body, budget);
        let interval = expected / INTERVALS as i32 + 1;
        // Native code does not count the instructions of expanded calls and of the steps of an
        // array iterator. They are less than the rest of these loops.
        let expands = ["add(", "twice", "read()", " of "]
            .iter()
            .any(|part| body.contains(part));
        let expanded = if expands { expected } else { 0 };
        assert!(
            (expected - interval..=expected + interval + expanded).contains(&actual),
            "{expected} {actual} {interval}: {body}"
        );
    }
}

#[test]
fn a_stop_from_another_thread_ends_native_loops() {
    for body in ["", "state.v = state.plain;", "add(n, 1);", "source.direct;"] {
        with_test_context(OptionsBuilder::new().jit(true), |mut cx| {
            let control = ExecutionControl::new(1);
            cx.vm().set_control(control.clone());
            let script = format!(
                r#"
                const state = {{ plain: 7, v: 0 }};
                const source = {{ get direct() {{ return state.plain; }} }};
                function add(a, b) {{ return a + b; }}
                let n = 1;
                while (true) {{ {body} n ^= 1; }}
                "#
            );
            let stopper = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(50));
                control.stop(1);
                std::time::Instant::now()
            });
            let source = Source::new_for_string("<stop>", Wtf8String::from_str(&script)).unwrap();
            assert!(matches!(
                cx.evaluate_script(Rc::new(source)),
                Err(BsError::Eval(EvalError::Terminated))
            ));
            // An interval takes microseconds. The rest is for a busy machine.
            assert!(stopper.join().unwrap().elapsed() < std::time::Duration::from_secs(5));
        });
    }
}
