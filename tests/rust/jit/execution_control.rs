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
