use std::{cell::RefCell, rc::Rc};

use super::{
    CacheIndex, HeapPtr, ObjectValue, PropertyKey, SetNamedPropertyInstruction, UnsignedWidthRepr,
    VM, Width,
};
use crate::{
    common::{options::OptionsBuilder, wtf_8::Wtf8String},
    parser::source::Source,
    runtime::{
        ContextBuilder, EvalResult,
        alloc_error::AllocError,
        error::BsError,
        gc::{GcType, Heap},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Site {
    Effect,
    Nested,
    Promotion,
    Continuation,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    TerminalRaise,
}

impl Site {
    fn from_key(key: PropertyKey) -> Option<Self> {
        if !key.is_string() {
            return None;
        }
        let name = key.as_string().as_flat();
        [
            ("testEffect", Self::Effect),
            ("testNestedOom", Self::Nested),
            ("testPromotionOom", Self::Promotion),
            ("testContinuation", Self::Continuation),
        ]
        .into_iter()
        .find_map(|(text, site)| name.eq_str(text).then_some(site))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Store {
    site: Site,
    frame: usize,
    opcode: usize,
    cache_index: usize,
    depth: usize,
}

#[derive(Debug)]
struct Observer {
    armed: Option<Site>,
    attempts: Vec<Store>,
    injected: Option<Store>,
    moved_caller_pc: bool,
    promoted_own_value: Option<f64>,
    method_attempts: Vec<(usize, u32)>,
    method_alloc_exits: usize,
    method_alloc_attempt: Option<(usize, u32)>,
    method_opcode_valid: bool,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    activation_stats:
        Option<(super::super::jit::JitStats, Vec<super::super::jit::JitActivationExitProfile>)>,
}

thread_local! {
    static OBSERVER: RefCell<Option<Observer>> = const { RefCell::new(None) };
}

pub(super) fn observe_store<W: Width>(vm: &VM, instr: &SetNamedPropertyInstruction<W>) {
    OBSERVER.with_borrow_mut(|observer| {
        let Some(observer) = observer else { return };
        let Some(site) = Site::from_key(vm.get_property_key_constant(instr.name_constant_index()))
        else {
            return;
        };
        let function = vm.closure().function_ptr();
        let bytecode = function.bytecode();
        observer.attempts.push(Store {
            site,
            frame: vm.fp() as usize,
            opcode: (instr as *const _ as usize) - (bytecode.as_ptr() as usize),
            cache_index: instr.cache_index().value().to_usize(),
            depth: vm.nested_dispatch_depth,
        });
    });
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) fn observe_method_call(vm: &VM, offset: u32) {
    OBSERVER.with_borrow_mut(|observer| {
        if let Some(observer) = observer {
            let function = vm.closure().function_ptr();
            observer.method_opcode_valid &=
                crate::runtime::bytecode::instruction::decode_width_and_opcode_at_index(
                    function.bytecode(),
                    offset as usize,
                )
                .opcode
                    == super::OpCode::CallWithReceiver;
            observer.method_attempts.push((vm.fp() as usize, offset));
        }
    });
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) fn observe_method_alloc() {
    OBSERVER.with_borrow_mut(|observer| {
        if let Some(observer) = observer {
            observer.method_alloc_exits += 1;
            observer.method_alloc_attempt = observer.method_attempts.last().copied();
        }
    });
}

fn take_failure(vm: &VM, site: Site) -> bool {
    OBSERVER.with_borrow_mut(|observer| {
        let Some(observer) = observer else {
            return false;
        };
        if observer.armed != Some(site) {
            return false;
        }
        let Some(attempt) = observer.attempts.last() else {
            return false;
        };
        if attempt.site != site || attempt.frame != vm.fp() as usize {
            return false;
        }
        observer.injected = Some(*attempt);
        observer.armed = None;
        true
    })
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) fn inject_terminal_raise() -> EvalResult<()> {
    let fail = OBSERVER.with_borrow_mut(|observer| {
        let Some(observer) = observer else {
            return false;
        };
        if observer.armed == Some(Site::TerminalRaise) {
            observer.armed = None;
            true
        } else {
            false
        }
    });
    if fail {
        Err(AllocError::oom().into())
    } else {
        Ok(())
    }
}

pub(super) fn inject_nested<W: Width>(
    vm: &mut VM,
    instr: &SetNamedPropertyInstruction<W>,
) -> EvalResult<()> {
    if !OBSERVER.with_borrow(|observer| {
        observer
            .as_ref()
            .is_some_and(|o| o.armed == Some(Site::Nested))
    }) || Site::from_key(vm.get_property_key_constant(instr.name_constant_index()))
        != Some(Site::Nested)
        || !take_failure(vm, Site::Nested)
    {
        return Ok(());
    }

    // This instruction has published after-PC. Its Rust caller's saved PC is also a GC root.
    let before_gc = vm.get_return_address();
    Heap::run_gc(vm.cx(), GcType::Normal);
    let moved = vm.get_return_address() != before_gc;
    OBSERVER.with_borrow_mut(|observer| observer.as_mut().unwrap().moved_caller_pc = moved);
    Err(AllocError::oom().into())
}

pub(super) fn inject_promotion<W: Width>(
    vm: &VM,
    cache_index: CacheIndex<W>,
    receiver: HeapPtr<ObjectValue>,
    key: PropertyKey,
) -> EvalResult<()> {
    // The promotion branch is invoked by the same cold store observed at the opcode entry.
    // Compare its cache index with the recorded attempt to avoid mistaking a subsequent store
    // in the same frame for the targeted store.
    if OBSERVER.with_borrow(|observer| {
        observer.as_ref().is_some_and(|observer| {
            observer.armed == Some(Site::Promotion)
                && observer
                    .attempts
                    .last()
                    .is_some_and(|attempt| attempt.cache_index == cache_index.value().to_usize())
        })
    }) && take_failure(vm, Site::Promotion)
    {
        // The fixture uses a shape-backed object. Read its own data slot directly
        // before failing, without dispatching JS or retaining a heap pointer.
        let shape = receiver.shape_ptr();
        assert!(!shape.is_map_mode());
        let property = shape.lookup_own_property(key).unwrap();
        assert!(!property.attributes.is_accessor());
        let value = receiver.lookup_location_unchecked(property.location);
        assert!(value.is_number());
        OBSERVER.with_borrow_mut(|observer| {
            observer.as_mut().unwrap().promoted_own_value = Some(value.as_number());
        });
        return Err(AllocError::oom().into());
    }
    Ok(())
}

fn evaluate_with_failure(
    script: &str,
    site: Site,
    options: OptionsBuilder,
) -> (Observer, bool, bool, u64) {
    let source = Rc::new(
        Source::new_for_string("<alloc regression>", Wtf8String::from_str(script)).unwrap(),
    );
    let options = options.build().unwrap();
    let cx = ContextBuilder::new()
        .set_options(Rc::new(options))
        .build()
        .unwrap();
    OBSERVER.with_borrow_mut(|observer| {
        assert!(observer.is_none());
        *observer = Some(Observer {
            armed: Some(site),
            attempts: vec![],
            injected: None,
            moved_caller_pc: false,
            promoted_own_value: None,
            method_attempts: vec![],
            method_alloc_exits: 0,
            method_alloc_attempt: None,
            method_opcode_valid: true,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            activation_stats: None,
        });
    });
    let (alloc, restored, native_alloc_exits) = cx.execute_then_drop(|mut cx| {
        let result = cx.evaluate_script(source);
        let vm = cx.vm();
        #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
        OBSERVER.with_borrow_mut(|observer| {
            observer.as_mut().unwrap().activation_stats =
                Some((vm.jit_stats(), vm.jit_activation_exit_profiles().to_vec()));
        });
        let restored = vm.fp().is_null()
            && vm.sp() as usize == vm.stack_ptr_end() as usize
            && vm.published_pc().is_null()
            && vm.nested_dispatch_depth == 0;
        (
            matches!(result, Err(BsError::Alloc(_))),
            restored,
            vm.jit_backoff_stats().set_named_property_alloc_exits,
        )
    });
    let observer = OBSERVER.with_borrow_mut(|observer| observer.take().unwrap());
    (observer, alloc, restored, native_alloc_exits)
}

#[test]
fn set_named_property_nested_alloc_through_builtin_restores_public_evaluation() {
    let script = r#"
        const markers = {};
        const inner = {
            set target(v) {
                markers.testNestedOom = v;
            }
        };
        const receiver = Object.create({
            set target(v) {
                markers.testEffect = v;
                if (markers.testEffect !== v) throw new Error("effect did not store");
                [0].forEach(() => {
                    inner.target = v;
                    markers.testContinuation = v;
                });
                markers.testContinuation = v;
            }
        });
        try {
            receiver.target = 7;
            markers.testContinuation = 1;
        } catch {
            markers.testContinuation = 2;
        } finally {
            markers.testContinuation = 3;
        }
    "#;
    let (observer, alloc, restored, _) =
        evaluate_with_failure(script, Site::Nested, OptionsBuilder::new());
    let sites: Vec<_> = observer
        .attempts
        .iter()
        .map(|attempt| attempt.site)
        .collect();
    assert_eq!(sites, [Site::Effect, Site::Nested]);
    assert_eq!(observer.injected, Some(observer.attempts[1]));
    assert!(observer.attempts[1].depth > observer.attempts[0].depth);
    assert!(observer.moved_caller_pc, "fixture did not move the saved caller PC");
    assert!(alloc, "public evaluator did not propagate Alloc");
    assert!(restored, "Alloc escaped with a live frame or stale PC/SP");
}

#[test]
fn set_named_property_post_store_alloc_at_live_cache_promotion() {
    let script = r#"
        const markers = {};
        function write(receiver, value) {
            receiver.testPromotionOom = value;
            markers.testContinuation = value;
        }
        const first = { first: 1, testPromotionOom: 0 };
        const second = { second: 1, testPromotionOom: 0 };
        write(first, 1);
        if (first.testPromotionOom !== 1) throw new Error("warmup did not store");
        write(second, 2);
        markers.testContinuation = 3;
    "#;
    let (observer, alloc, restored, _) =
        evaluate_with_failure(script, Site::Promotion, OptionsBuilder::new());
    let sites: Vec<_> = observer
        .attempts
        .iter()
        .map(|attempt| attempt.site)
        .collect();
    assert_eq!(sites, [Site::Promotion, Site::Continuation, Site::Promotion]);
    assert_eq!(observer.attempts[0].opcode, observer.attempts[2].opcode);
    assert_eq!(observer.injected, Some(observer.attempts[2]));
    assert_eq!(observer.promoted_own_value, Some(2.0));
    assert!(alloc, "public evaluator did not propagate Alloc");
    assert!(restored, "Alloc escaped with a live frame or stale PC/SP");
}

#[test]
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_set_named_property_alloc_exit_propagates_after_store_without_running_js_handlers() {
    let script = r#"
        const markers = {};
        function write(receiver, next) {
            for (let i = 0; i < 64; i++) {
                receiver.testPromotionOom = i;
                if (i >= 39) receiver = next;
            }
            markers.testContinuation = 1;
        }
        const first = { first: 1, testPromotionOom: 0 };
        // The megamorphic store helper only writes existing properties. Adding one
        // takes the generic store, which promotes the cache.
        const second = { second: 1 };
        try {
            write(first, second);
        } catch {
            markers.testContinuation = 2;
        } finally {
            markers.testContinuation = 3;
        }
    "#;
    for (resume, combined) in [(false, false), (true, false), (true, true)] {
        let options = OptionsBuilder::new()
            .jit(true)
            .jit_set_named_property_resume(resume)
            .jit_set_named_property_combined(combined);
        let (observer, alloc, restored, native_alloc_exits) =
            evaluate_with_failure(script, Site::Promotion, options);
        assert_eq!(native_alloc_exits, 1);
        assert_eq!(observer.attempts.last().copied(), observer.injected);
        assert!(
            observer
                .attempts
                .iter()
                .all(|attempt| attempt.site == Site::Promotion)
        );
        assert_eq!(observer.promoted_own_value, Some(40.0));
        assert!(alloc, "public evaluator did not propagate Alloc");
        assert!(restored, "Alloc escaped with a live frame or stale PC/SP");
    }
}

#[test]
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_method_call_nested_alloc_is_terminal_and_does_not_replay() {
    use crate::common::options::JitReadTier;
    let script = r#"
        const markers = {};
        const inner = { set target(v) { markers.testNestedOom = v; } };
        const receiver = { run() {
            markers.testEffect = this.i;
            if (this.i >= 40) inner.target = this.i;
            this.i++;
        }, i: 0 };
        function drive(target, n) {
            let i = 0;
            while (i < n) { target.run(); i++; }
        }
        try {
            drive(receiver, 64);
            markers.testContinuation = 1;
        } catch {
            markers.testContinuation = 2;
        } finally {
            markers.testContinuation = 3;
        }
    "#;
    let options = OptionsBuilder::new()
        .jit(true)
        .jit_stats(true)
        .jit_read_tier(Some(JitReadTier::MethodCall));
    let (observer, alloc, restored, _) = evaluate_with_failure(script, Site::Nested, options);
    assert_eq!(observer.method_alloc_exits, 1, "failure did not cross the native method helper");
    assert!(!observer.method_attempts.is_empty(), "native method was not attempted");
    assert!(observer.method_opcode_valid, "observed helper site was not CallWithReceiver");
    assert_eq!(observer.method_alloc_attempt, observer.method_attempts.last().copied());
    assert_eq!(
        observer
            .attempts
            .iter()
            .filter(|a| a.site == Site::Effect)
            .count(),
        41,
        "method side effect must occur exactly once per iteration through the failure"
    );
    assert_eq!(observer.attempts.last().copied(), observer.injected);
    assert_eq!(observer.injected.unwrap().site, Site::Nested);
    assert!(
        observer
            .attempts
            .iter()
            .all(|a| a.site != Site::Continuation),
        "execution continued or entered a JS catch/finally"
    );
    assert!(alloc, "public evaluator did not propagate Alloc");
    assert!(restored, "Alloc escaped with a live frame or stale PC/SP");
}

#[test]
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_terminal_raise_alloc_records_unknown_progress() {
    let script = r#"
        function fail() {
            for (let i = 0; i < 100; i++) {
                if (i === 40) throw 1;
            }
        }
        fail();
    "#;
    let (observer, alloc, restored, _) = evaluate_with_failure(
        script,
        Site::TerminalRaise,
        OptionsBuilder::new().jit(true).jit_stats(true),
    );
    assert!(alloc && restored, "allocation failure was not propagated cleanly");
    assert_eq!(observer.armed, None, "native throw did not reach fault hook");
    let (stats, rows) = observer.activation_stats.unwrap();
    assert!(stats.native_entries > 0, "{stats:?}");
    assert_eq!(rows.iter().map(|row| row.exits).sum::<u64>(), stats.native_entries);
    assert_eq!(rows.iter().map(|row| row.completed).sum::<u64>(), stats.native_instructions);
    let row = rows
        .iter()
        .find(|row| row.reason == "Raise" && row.opcode == "Throw")
        .expect("missing raw Raise/Throw exit");
    assert_eq!((row.exits, row.completed, row.short, row.unknown_completed), (1, 0, 0, 1));
}
