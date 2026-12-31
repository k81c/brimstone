//! Functions of a script or module get their bytecode when they are first called.
//!
//! Until then a function is only a `BytecodeFunction` with what can be observed without a
//! call, and the single instruction `GenerateFunction` as its bytecode. That instruction
//! has the function generated from the AST, which is kept until no function needs it any
//! more, and goes on with the result in the same stack frame.

use std::{collections::HashMap, rc::Rc};

use crate::{
    parser::{ParseContext, analyze::AnalyzedProgramResult},
    runtime::{
        Context, EvalResult, Handle, HeapPtr, Value,
        bytecode::{
            constant_table::ConstantTable,
            function::{BytecodeFunction, ClosureObject},
            generator::{BytecodeProgramGenerator, EmitError, UngeneratedFunction},
        },
        error::syntax_error,
    },
};

/// An analyzed program along with the arena of its AST.
pub struct ParsedProgram {
    // Refers to the context, so it must be dropped first.
    program: AnalyzedProgramResult<'static>,
    _context: Box<ParseContext>,
}

impl ParsedProgram {
    pub fn new<E>(
        context: ParseContext,
        parse: impl for<'a> FnOnce(&'a ParseContext) -> Result<AnalyzedProgramResult<'a>, E>,
    ) -> Result<Rc<Self>, E> {
        let context = Box::new(context);
        // The program only leaves this struct with a lifetime bound to it.
        let program = parse(unsafe { &*std::ptr::from_ref(&*context) })?;
        Ok(Rc::new(Self { program, _context: context }))
    }

    pub fn program(&self) -> &AnalyzedProgramResult<'_> {
        // The type is invariant because of its cells, but nothing is stored through this.
        unsafe { self.program_unbound() }
    }

    /// The caller must not keep it for longer than this program.
    pub(super) unsafe fn program_unbound<'a>(&self) -> &'a AnalyzedProgramResult<'a> {
        unsafe { std::mem::transmute(&self.program) }
    }
}

struct Entry {
    /// Weak.
    stub: HeapPtr<BytecodeFunction>,
    function: Rc<UngeneratedFunction>,
}

/// The functions that have not been generated yet.
#[derive(Default)]
pub struct LazyFunctions {
    entries: HashMap<u32, Entry, rustc_hash::FxBuildHasher>,
    next_id: u32,
}

impl LazyFunctions {
    /// The ID that the next function to be added will have.
    pub(super) fn next_id(&self) -> u32 {
        self.next_id
    }

    pub(super) fn add(&mut self, stub: HeapPtr<BytecodeFunction>, function: UngeneratedFunction) {
        self.entries
            .insert(self.next_id, Entry { stub, function: Rc::new(function) });
        self.next_id += 1;
    }

    /// Forget the functions that were collected. `resolve` returns where a function has been
    /// moved to.
    pub fn update_after_gc(
        &mut self,
        resolve: impl Fn(HeapPtr<BytecodeFunction>) -> Option<HeapPtr<BytecodeFunction>>,
    ) {
        self.entries.retain(|_, entry| match resolve(entry.stub) {
            Some(stub) => {
                entry.stub = stub;
                true
            }
            None => false,
        });
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Generate the function of a closure if that has not been done, so that everything about
/// it is known. May allocate.
pub fn ensure_generated(cx: Context, mut closure: Handle<ClosureObject>) -> EvalResult<()> {
    if closure.function_ptr().is_generated() {
        return Ok(());
    }
    let function = generated_function(cx, closure.function())?;
    closure.set_function(*function);
    Ok(())
}

/// The function that takes the place of `stub`.
pub fn generated_function(
    mut cx: Context,
    mut stub: Handle<BytecodeFunction>,
) -> EvalResult<Handle<BytecodeFunction>> {
    if let Some(function) = stub.generated_ptr() {
        // For another closure.
        return Ok(function.to_handle());
    }
    let id = stub.lazy_id();
    let entry = cx
        .lazy_functions
        .entries
        .get(&id)
        .expect("function is live");
    let source = entry.function.clone();
    let function = match BytecodeProgramGenerator::generate_lazy_function(cx, stub, &source) {
        Ok(function) => function,
        Err(EmitError::Alloc(error)) => return Err(error.into()),
        Err(error) => return syntax_error(cx, &error.to_string()),
    };
    let table = ConstantTable::new(
        cx,
        vec![Value::heap_item(function.as_any()).to_handle(cx)],
        /* metadata: is a value */ vec![0],
    )?;
    stub.set_generated(*table);
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    if stub.is_stub_in_code() {
        cx.vm().forget_closures_of(*stub);
    }
    cx.lazy_functions.entries.remove(&id);
    Ok(function)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        common::wtf_8::Wtf8String,
        handle_scope,
        parser::source::Source,
        runtime::{
            ContextBuilder,
            gc::{GcType, Heap},
        },
    };

    #[test]
    fn functions_are_forgotten_when_generated_or_collected() {
        let cx = ContextBuilder::new().build().unwrap();
        cx.execute_then_drop(|mut cx| {
            let mut run = |code: &str| {
                let source = Source::new_for_string("test.js", Wtf8String::from_str(code)).unwrap();
                handle_scope!(cx, assert!(cx.evaluate_script(Rc::new(source)).is_ok()));
                Heap::run_gc(cx, GcType::Normal);
                cx.lazy_functions.entries.len()
            };
            // The body of `outer` has not been looked at.
            assert_eq!(run("function outer() { return () => () => 1; } var kept = outer;"), 1);
            // Now the arrow function in it is known, and kept by the constants of `outer`.
            assert_eq!(run("var arrow = outer();"), 1);
            assert_eq!(run("if (arrow()() !== 1) throw new Error();"), 0);
            assert_eq!(run("var dead = function () {}; function f() {}"), 2);
            // The program of the first script still has them as constants, unlike these.
            assert_eq!(run("dead(); f();"), 0);
            assert_eq!(run("(() => { (() => { function never() {} })(); })();"), 0);
        });
    }
}
