use std::rc::Rc;

use brimstone_core::{
    common::{
        error::{FormatOptions, print_error_message_and_exit},
        options::{Args, Options},
        terminal::stderr_should_use_colors,
    },
    parser::source::Source,
    runtime::{BsResult, Context, ContextBuilder, alloc_error::AllocResult},
};
use clap::Parser;

fn parse_options(args: &Args) -> Rc<Options> {
    match Options::new_from_args(args) {
        Ok(options) => Rc::new(options),
        Err(err) => print_error_message_and_exit(&err.to_string()),
    }
}

fn create_context(args: &Args) -> AllocResult<Context> {
    let options = parse_options(args);
    let cx = ContextBuilder::new().set_options(options).build()?;

    cx.initial_realm().install_optional_globals(cx)?;

    #[cfg(feature = "gc_stress_test")]
    {
        let mut cx = cx;
        cx.enable_gc_stress_test();
    }

    Ok(cx)
}

fn evaluate(mut cx: Context, args: &Args) -> BsResult<()> {
    for file in &args.files {
        let source = Rc::new(Source::new_from_file(file)?);

        if args.module {
            cx.evaluate_module(source)?;
        } else {
            cx.evaluate_script(source)?;
        }
    }

    Ok(())
}

fn unwrap_error_or_exit<T>(cx: Context, result: BsResult<T>) -> T {
    match result {
        Ok(value) => value,
        Err(err) => {
            let supports_color = stderr_should_use_colors(&cx.options);
            let format_options = FormatOptions::new(supports_color);

            print_error_message_and_exit(&err.format(cx, &format_options));
        }
    }
}

/// Wrapper to pretty print errors
fn main() {
    // Global initialization
    brimstone_serialized_heap::init();

    let args = Args::parse();
    let cx = create_context(&args).expect("Failed to create initial Context");

    cx.execute_then_drop(|cx| {
        let result = evaluate(cx, &args);

        if brimstone_core::runtime::bytecode::p1::enabled() {
            let mut cx = cx;
            let stats = cx.vm().jit_backoff_stats();
            brimstone_core::runtime::bytecode::p1::dump(
                stats.chain_calls,
                cx.vm().jit_chain_returns(),
                stats.return_vm_entries,
                stats.return_jit_entries,
            );
        }

        if args.jit_stats {
            let mut cx = cx;
            eprintln!("{:?}", cx.vm().jit_stats());
            eprintln!("{:?}", cx.vm().jit_backoff_stats());
            for (opcode, stats) in cx.vm().jit_opcode_stats() {
                eprintln!("{opcode:?}: {stats:?}");
            }
            for row in cx.vm().jit_activation_exit_profiles() {
                eprintln!(
                    "jit-exit origin={} reason={} opcode={} exits={} completed={} short={} unknown_completed={}",
                    row.origin, row.reason, row.opcode, row.exits, row.completed, row.short,
                    row.unknown_completed
                );
            }
            for row in cx.vm().jit_method_call_profiles() {
                eprintln!("{:?}", row);
            }
            for row in cx.vm().jit_exit_profiles() {
                eprintln!("{:?}", row);
            }
        }

        #[cfg(feature = "handle_stats")]
        println!("{:?}", cx.heap.info().handle_context().handle_stats());

        unwrap_error_or_exit(cx, result);
    })
}
