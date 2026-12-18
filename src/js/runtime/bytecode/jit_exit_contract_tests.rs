use super::{DecodedJitExit, JitExitControl, JitExitKind, decode_jit_exit};

fn pack_result(offset: u32, kind: JitExitKind, remaining: u32) -> u64 {
    // Mirrors the generated epilogue: `((kind << 32) | offset) | (remaining << 40)`.
    ((remaining as u64) << 40) | ((kind as u64) << 32) | offset as u64
}

fn decode(offset: u32, kind: JitExitKind, remaining: u32, budget: u32) -> DecodedJitExit {
    decode_jit_exit(pack_result(offset, kind, remaining), budget)
}

#[test]
fn legacy_generated_result_packing_preserves_offsets_and_accounting() {
    // Three bytecodes have completed before an unexecuted instruction exits.
    for kind in [
        JitExitKind::Guard,
        JitExitKind::Unsupported,
        JitExitKind::PropertyCacheMiss,
    ] {
        let exit = decode(23, kind, 96, 100);
        assert_eq!(exit.offset, 23);
        assert_eq!(exit.completed, Some(3));
        assert_eq!(exit.control, JitExitControl::ResumeAtOffset);
    }

    let budget = decode(40, JitExitKind::Budget, 0, 100);
    assert_eq!(budget.offset, 40);
    assert_eq!(budget.completed, Some(100));
}

#[test]
fn helper_outcomes_do_not_retry_completed_store_or_count_alloc_as_completion() {
    // B=100, R=96: three earlier bytecodes plus the SetNamedProperty.
    let preflight = decode(51, JitExitKind::PreflightMiss, 96, 100);
    assert_eq!(preflight.completed, Some(3));
    assert_eq!(preflight.control, JitExitControl::ResumeAtOffset);

    let completed = decode(52, JitExitKind::Completed, 96, 100);
    assert_eq!(completed.completed, Some(4));
    assert_eq!(completed.control, JitExitControl::ResumeAtOffset);

    let thrown = decode(53, JitExitKind::Throw, 96, 100);
    assert_eq!(thrown.completed, Some(4));
    assert_eq!(thrown.control, JitExitControl::ThrowAtOffset);

    let alloc = decode(54, JitExitKind::Alloc, 96, 100);
    assert_eq!(alloc.completed, None);
    assert_eq!(alloc.control, JitExitControl::AllocTerminal);
    let stopped = decode(55, JitExitKind::Terminated, 96, 100);
    assert_eq!(stopped.completed, None);
    assert_eq!(stopped.control, JitExitControl::Terminated);
}

#[test]
fn accounting_boundary_charges_exactly_one_attempted_instruction() {
    assert_eq!(decode(0, JitExitKind::PreflightMiss, 0, 1).completed, Some(0));
    assert_eq!(decode(1, JitExitKind::Completed, 0, 1).completed, Some(1));
    assert_eq!(decode(2, JitExitKind::Throw, 0, 1).completed, Some(1));
    assert_eq!(decode(3, JitExitKind::Alloc, 0, 1).completed, None);
}

#[test]
#[should_panic(expected = "invalid exit kind")]
fn rejects_unknown_native_exit_status() {
    let _ = decode_jit_exit((15u64 << 32) | 7, 100);
}

#[test]
#[should_panic(expected = "excess budget")]
fn rejects_remaining_budget_larger_than_entry_budget() {
    let _ = decode_jit_exit(pack_result(0, JitExitKind::Budget, 101), 100);
}

#[test]
fn frame_boundaries_count_the_instruction_and_keep_diagnostic_offset() {
    for (kind, control) in [
        (JitExitKind::FrameHandoff, JitExitControl::FrameHandoff),
        (JitExitKind::DispatchReturn, JitExitControl::DispatchReturn),
        (JitExitKind::Return, JitExitControl::Return),
        (JitExitKind::Raise, JitExitControl::Raise),
        (JitExitKind::Suspend, JitExitControl::Suspend),
    ] {
        let exit = decode(123, kind, 96, 100);
        assert_eq!(exit.offset, 123);
        assert_eq!(exit.completed, Some(4));
        assert_eq!(exit.control, control);
        assert_eq!(decode(123, kind, 0, 1).completed, Some(1));
    }
}
