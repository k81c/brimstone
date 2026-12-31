use std::{
    hash::{Hash, Hasher},
    num::NonZeroUsize,
    ops::{Deref, DerefMut},
    ptr::NonNull,
    rc::Rc,
};

use rand::{SeedableRng, rngs::StdRng};
use timezone_provider::tzif::CompiledTzdbProvider;

use crate::{
    common::{
        constants::NANOSECONDS_IN_ONE_MILLISECOND,
        filesystem::FileNameReserver,
        numeric::Numeric,
        options::Options,
        serialized_heap::SerializedHeap,
        time::{get_current_unix_time_millis, get_current_unix_time_nanos},
        wtf_8::{Wtf8Str, Wtf8String},
    },
    eval_err, handle_scope, handle_scope_guard, impl_hash_map_instance, must_a,
    parser::{
        ParseContext, analyze::analyze, parse_module, parse_script, print_program,
        regexp::RegExpFlags, source::Source,
    },
    runtime::{
        EvalResult, Handle, HeapPtr, PropertyKey, SymbolValue, Value,
        alloc_error::AllocResult,
        array_properties::{ArrayProperties, DenseArrayProperties},
        builtin_names::{BuiltinNames, BuiltinSymbols},
        bytecode::{
            generator::{BytecodeProgramGenerator, BytecodeScript},
            lazy::{LazyFunctions, ParsedProgram},
            vm::VM,
        },
        collections::{
            FastHasher, HashDosResistantHasher, HashMapInstance, VecInstance,
            hash_map::BsHashMapField, index_map::IndexMapInstance, vec::ValueVec,
        },
        common_shapes::CommonShape,
        error::BsResult,
        for_in_iterator::ForInEnumCacheEntry,
        gc::{GarbageCollector, Heap, HeapItem, HeapRootsDeserializer, HeapVisitor},
        get,
        interned_strings::InternedStrings,
        intrinsics::{intrinsics::Intrinsic, rust_runtime::RustRuntimeFunctionRegistry},
        module::{
            execute::execute_module,
            import_attributes::ImportAttributes,
            module::{DynModule, HeapDynModule},
            source_text_module::SourceTextModule,
        },
        object_value::{NamedPropertiesMap, ObjectValue},
        realm::Realm,
        regexp::{compiled_regexp::CompiledRegExp, matcher::MatchEngineCache},
        shape::Shape,
        shape_registry::ShapeRegistry,
        string_value::{FlatString, StringValue},
        tasks::TaskQueue,
    },
};

/// Top level context for the JS runtime. Contains the heap, execution contexts, etc.
/// Must never be moved, as there may be internal pointers held.
///
/// Includes properties from section Agent (https://tc39.es/ecma262/#sec-agents)
///
/// Contexts are always represented by a pointer to the Context itself. A mutable reference to a
/// Context can be obtained from any reference to the heap. To avoid breaking Rust's mutable
/// aliasing rules, we must pass around a Context pointer that allows deref access to its individual
/// fields instead of passing around a `&mut Context`. This allows us to safely interweave Context
/// mutations from different Context pointers.
///
/// Note that Contexts are not automatically dropped. Contexts must be manually dropped with
/// Context::drop or Context::execute_then_drop.
#[derive(Copy, Clone)]
pub struct Context {
    ptr: NonNull<ContextCell>,
}

pub struct ContextCell {
    pub heap: Heap,

    /// Generation counter bumped by every garbage collection. The JIT's
    /// inline allocation region (carved out of the heap semispace for
    /// generated-code bump allocation) records the epoch it was carved
    /// in; generated code compares the two before bumping, so a region
    /// left pointing into the old semispace after a collection is never
    /// used. Kept next to the heap so generated code reaches it through
    /// the same context pointer.
    pub gc_epoch: u64,
    pub names: BuiltinNames,
    pub symbols: BuiltinSymbols,
    pub shapes: ShapeRegistry,
    pub rust_runtime_functions: RustRuntimeFunctionRegistry,

    /// The virtual machine used to execute bytecode.
    pub vm: Option<Box<VM>>,

    /// The initial realm for this context. Either provided by the host environment or set up during
    /// context initialization.
    initial_realm: HeapPtr<Realm>,

    /// The task queue of all pending tasks.
    task_queue: TaskQueue,

    // Canonical values
    undefined: Value,
    null: Value,
    empty: Value,
    true_: Value,
    false_: Value,
    zero: Value,
    one: Value,
    negative_one: Value,
    nan: Value,

    /// Canonical string values for strings that appear in the AST
    pub interned_strings: InternedStrings,

    /// All symbols that have been registered under a specific key with `Symbol.for`.
    global_symbol_registry: HeapPtr<GlobalSymbolRegistryMap>,

    /// Cache modules by their canonical absolute path and import attributes
    pub modules: HeapPtr<ModuleCacheMap>,

    /// An empty value vector (used as the initial value for named properties arrays)
    pub default_named_properties_array: HeapPtr<ValueVec>,

    /// An empty named properties map to use as the initial value for named properties maps
    pub default_named_properties_map: HeapPtr<NamedPropertiesMap>,

    /// An empty, dense array properties object to use as the initial value for array properties
    pub default_array_properties: HeapPtr<ArrayProperties>,

    /// Options passed to this program.
    pub options: Rc<Options>,

    /// Reserves unique file paths for any debug files written during this session.
    pub debug_file_name_reserver: FileNameReserver,

    /// Set once module resolution has been completed.
    pub has_finished_module_resolution: bool,

    /// Counter for the [[AsyncEvaluation]] slot of SourceTextModule
    pub async_evaluation_counter: NonZeroUsize,

    /// Random number generator used within this context.
    pub rand: StdRng,

    /// Shared buffers used by the match engine to avoid having to reallocate on every match.
    pub regexp_match_engine_cache: MatchEngineCache,

    /// Bounded cache of compiled regexps keyed by pattern string
    /// identity + flags (round E2): `new RegExp(sameString, flags)`
    /// in a loop otherwise re-parses and re-compiles on every
    /// construction (~6us for typical patterns, dominating
    /// dynamic-regexp workloads). Strings are immutable, so
    /// identity implies identical content; distinct string objects
    /// with equal content simply miss. Entries are GC roots
    /// (visited in visit_post_initialization_roots), capped at
    /// REGEXP_COMPILE_CACHE_CAPACITY with oldest-first eviction,
    /// and cleared before heap serialization. CompiledRegExp
    /// carries no realm state and is already shared verbatim when
    /// constructing from an existing RegExp.
    pub regexp_compile_cache: Vec<(HeapPtr<StringValue>, RegExpFlags, HeapPtr<CompiledRegExp>)>,

    /// Shape-keyed for-in enumeration cache: named enumerable keys per
    /// prototype level for a receiver shape, validated by B3 validity
    /// epochs (see for_in_iterator::ForInEnumCacheEntry). Entries are
    /// GC roots (visited in visit_post_initialization_roots), bounded
    /// with oldest-first eviction, and cleared before heap
    /// serialization.
    pub for_in_enum_cache: Vec<ForInEnumCacheEntry>,

    /// Functions that are generated when they are called.
    pub lazy_functions: LazyFunctions,

    /// Canonical single-code-unit strings for Latin-1 code units,
    /// filled lazily by charAt/at. Lexer-style code materializes a
    /// fresh one-char string per character otherwise; string
    /// identity is unobservable, so sharing one instance per code
    /// unit is exact. Entries are GC roots (visited in
    /// visit_post_initialization_roots) and cleared before heap
    /// serialization.
    pub single_char_strings: [Option<HeapPtr<FlatString>>; 256],

    /// If set, this is the unix time in nanoseconds.
    mocked_unix_time_nanos: Option<u128>,

    /// Time zone provider used for Temporal operations.
    temporal_provider: CompiledTzdbProvider,

    /// Global `__main__` captured by the embed API, if any. Kept as a GC root so it can be called
    /// repeatedly without re-running the wrapper script.
    pub embed_main: Option<Value>,

    /// Current number of active native operations (parser / JSON / RegExp / call_from_rust).
    /// Thread-local by construction: a Context never leaves its worker thread.
    pub native_depth: std::cell::Cell<u32>,

    /// Dynamically installed host functions, dispatched by the `__host_call__` intrinsic (M2 F7).
    pub host_functions: Vec<(String, HostFunction)>,
}

/// A callback installed by the embedder. It receives the live `Context` and the raw arguments and
/// returns a JS value. Callbacks must not retain `Handle`s past the call.
pub type HostFunction = Box<dyn FnMut(Context, &[Handle<Value>]) -> EvalResult<Handle<Value>>>;

impl Context {
    fn new(options: Rc<Options>) -> AllocResult<Context> {
        let cx_cell = Box::new(ContextCell {
            heap: Heap::new(options.min_heap_size),
            gc_epoch: 0,
            global_symbol_registry: HeapPtr::uninit(),
            names: BuiltinNames::uninit(),
            symbols: BuiltinSymbols::uninit(),
            shapes: ShapeRegistry::uninit_empty(),
            rust_runtime_functions: RustRuntimeFunctionRegistry::new(),
            vm: None,
            initial_realm: HeapPtr::uninit(),
            task_queue: TaskQueue::new(),
            undefined: Value::undefined(),
            null: Value::null(),
            empty: Value::empty(),
            true_: Value::bool(true),
            false_: Value::bool(false),
            zero: Value::smi(0),
            one: Value::smi(1),
            negative_one: Value::smi(-1),
            nan: Value::nan(),
            interned_strings: InternedStrings::uninit(),
            modules: HeapPtr::uninit(),
            default_named_properties_array: HeapPtr::uninit(),
            default_named_properties_map: HeapPtr::uninit(),
            default_array_properties: HeapPtr::uninit(),
            options: options.clone(),
            debug_file_name_reserver: FileNameReserver::new(),
            has_finished_module_resolution: false,
            async_evaluation_counter: NonZeroUsize::MIN,
            // We want the initial heap generation to be deterministic so use seeded PRNG. After
            // initial heap has been set up switch to a PRNG seeded from a random source.
            rand: StdRng::from_seed([0; 32]),
            regexp_match_engine_cache: MatchEngineCache::default(),
            regexp_compile_cache: Vec::new(),
            for_in_enum_cache: Vec::new(),
            lazy_functions: Default::default(),
            single_char_strings: [None; 256],
            mocked_unix_time_nanos: None,
            temporal_provider: CompiledTzdbProvider::default(),
            embed_main: None,
            native_depth: std::cell::Cell::new(0),
            host_functions: Vec::new(),
        });

        let mut cx = Context::from_ptr(NonNull::from(Box::leak(cx_cell)));

        cx.heap.info().set_context(cx);
        cx.vm = Some(Box::new(VM::new(cx)));

        if let Some(serialized_heap) = options.serialized_heap {
            cx.init_heap_from_serialized(serialized_heap);
        } else {
            cx.init_heap_allocated_context_fields()?;
        }

        // Stop using deterministic PRNG
        cx.rand = StdRng::from_entropy();

        Ok(cx)
    }

    fn init_heap_allocated_context_fields(&mut self) -> AllocResult<()> {
        let mut cx = *self;

        // Initialize all uninitialized fields
        handle_scope!(cx, {
            cx.shapes = ShapeRegistry::new(cx)?;
            ShapeRegistry::init(cx)?;
            InternedStrings::init(cx)?;

            cx.init_builtin_names()?;
            cx.init_builtin_symbols()?;

            cx.global_symbol_registry = GlobalSymbolRegistryMap::new_initial(cx)?;
            cx.modules = ModuleCacheMap::new_initial(cx)?;

            cx.default_named_properties_array = ValueVec::new(cx, 0)?;
            cx.default_named_properties_map = NamedPropertiesMap::new(cx, 0)?;
            cx.default_array_properties = DenseArrayProperties::new(cx, 0)?.cast();

            cx.initial_realm = *Realm::new(cx)?;

            Ok(())
        })?;

        // Stop allocating into the permanent heap
        cx.heap.mark_current_semispace_as_permanent();

        Ok(())
    }

    /// Initialize this context from a serialized heap.
    ///
    /// Deserializes heap including fixing up heap roots for all heap allocated fields in the
    /// context.
    fn init_heap_from_serialized(&mut self, serialized: &SerializedHeap) {
        let mut cx = *self;

        // Initialize all uninitialized fields
        cx.shapes = ShapeRegistry::uninit();

        // Deserialize the heap roots
        HeapRootsDeserializer::deserialize(cx, serialized);
        self.heap.init_from_serialized(cx, serialized);
    }

    pub fn from_ptr(ptr: NonNull<ContextCell>) -> Context {
        Context { ptr }
    }

    /// Execute a function then drop this Context.
    pub fn execute_then_drop<R>(self, f: impl FnOnce(Context) -> R) -> R {
        let result = f(self);
        self.drop();
        result
    }

    pub fn drop(self) {
        unsafe { drop(Box::from_raw(self.ptr.as_ptr())) }
    }

    pub fn vm(&mut self) -> &mut VM {
        self.vm.as_mut().unwrap()
    }

    pub fn task_queue(&mut self) -> &mut TaskQueue {
        &mut self.task_queue
    }

    #[inline]
    pub fn initial_realm_ptr(&self) -> HeapPtr<Realm> {
        self.initial_realm
    }

    #[inline]
    pub fn initial_realm(&self) -> Handle<Realm> {
        self.initial_realm_ptr().to_handle()
    }

    pub fn evaluate_script(&mut self, source: Rc<Source>) -> BsResult<()> {
        let _native_guard = crate::runtime::native_guard::NativeGuard::new(*self)?;

        // Parse script and perform semantic analysis
        let pcx = ParseContext::new(source);
        let program = ParsedProgram::new(pcx, |pcx| {
            let parse_result = parse_script(pcx, self.options.clone())?;

            if self.options.print_ast {
                println!("{}", print_program(&parse_result));
            }

            if self.options.parse_stats {
                println!("{:#?}", pcx.stats());
            }

            Ok(analyze(parse_result)?) as BsResult<_>
        })?;

        // Generate bytecode for the program
        let bytecode_script = BytecodeProgramGenerator::generate_script_lazily(
            *self,
            &program,
            self.initial_realm(),
        )?;

        // Execute in the bytecode interpreter
        self.run_script(bytecode_script)?;

        Ok(())
    }

    pub fn evaluate_module(&mut self, source: Rc<Source>) -> BsResult<()> {
        // Parse module and perform semantic analysis
        let pcx = ParseContext::new(source);
        let program = ParsedProgram::new(pcx, |pcx| {
            let parse_result = parse_module(pcx, self.options.clone())?;

            if self.options.print_ast {
                println!("{}", print_program(&parse_result));
            }

            if self.options.parse_stats {
                println!("{:#?}", pcx.stats());
            }

            Ok(analyze(parse_result)?) as BsResult<_>
        })?;

        // Generate bytecode for the program
        let module = BytecodeProgramGenerator::generate_module_lazily(
            *self,
            &program,
            self.initial_realm(),
        )?;

        // Load modules and execute in the bytecode interpreter
        self.run_module(module)?;

        Ok(())
    }

    /// Execute a program, running until the task queue is empty.
    pub fn run_script(&mut self, bytecode_script: BytecodeScript) -> EvalResult<()> {
        self.with_initial_realm_stack_frame(self.initial_realm_ptr(), |mut cx| {
            cx.vm().execute_script(bytecode_script)
        })?;

        self.run_all_tasks()?;

        Ok(())
    }

    /// Capture the global `__main__` function created by a previously executed wrapper script.
    ///
    /// The function is stored as a GC root so that it can be called once per document using
    /// `call_main`, without re-running stdlib / prelude / wrapper.
    pub fn capture_main(&mut self) -> BsResult<()> {
        handle_scope_guard!(*self);

        let global = self.initial_realm().global_object().as_object();
        let key = PropertyKey::string_handle(*self, self.alloc_static_string("__main__")?)?;
        let value = get(*self, global, key)?;

        if !crate::runtime::type_utilities::is_callable(value) {
            crate::runtime::error::type_error_value(*self, "__main__ is not callable")?;
        }

        self.embed_main = Some(*value);
        Ok(())
    }

    /// Call the captured `__main__` once. This is the per-document entry point of the embed API.
    pub fn call_main(&mut self, argument: Handle<Value>) -> EvalResult<Handle<Value>> {
        let main = match self.embed_main {
            Some(value) => value.to_handle(*self),
            None => {
                crate::runtime::error::type_error_value(*self, "__main__ was not captured")?;
                unreachable!()
            }
        };

        handle_scope!(*self, {
            let receiver = self.undefined();
            self.vm().call_from_rust(main, receiver, &[argument])
        })
    }

    /// Install a named host function callable from JS through `__host_call__(name, ...args)`.
    pub fn install_host_function(&mut self, name: &str, callback: HostFunction) {
        self.host_functions.push((name.to_owned(), callback));
    }

    /// Invoke a dynamically installed host function by name. Unknown names throw a catchable
    /// `ReferenceError`.
    pub fn call_host_function(
        &mut self,
        name: &str,
        args: &[Handle<Value>],
    ) -> EvalResult<Handle<Value>> {
        let cx = *self;
        // Remove the callback before invoking it. Holding an `iter_mut()` borrow across the call
        // would let a re-entrant `install_host_function` reallocate the Vec and invalidate it.
        let Some(index) = self
            .host_functions
            .iter()
            .position(|(registered_name, _)| registered_name == name)
        else {
            let error = crate::runtime::error::reference_error_value(
                cx,
                &format!("host function '{name}' is not registered"),
            )?;
            return crate::eval_err!(error);
        };

        let mut callback = self.host_functions.remove(index);
        let result = callback.1(cx, args);
        // A callback that installs functions appends at the end; reinserting at the original
        // index keeps every other registration intact.
        self.host_functions.insert(index, callback);
        result
    }

    /// Return the Brimstone-formatted stack trace of an error value as a newline-separated string.
    ///
    /// Uses the same frame rendering path as `console.error`, capped by `max_backtrace_frames`.
    /// No user JS is called: only the cached `ErrorObject` stack frames are read (M2 F5).
    pub fn error_stack_string(&mut self, handle: Handle<Value>) -> BsResult<String> {
        handle_scope_guard!(*self);

        let Some(mut error) =
            handle.as_opt::<crate::runtime::intrinsics::error_object::ErrorObject>()
        else {
            return Ok(String::new());
        };

        let stack_trace = error.get_stack_trace(*self)?;
        let wtf8 = stack_trace.frames.to_wtf8_string();
        Ok(String::from_utf8_lossy(wtf8.as_bytes()).into_owned())
    }

    /// Drain the embedded console buffer into lines, clearing it. Returns an empty vector when the
    /// host has not installed a buffer (e.g. the upstream CLI, which still prints to stdout).
    pub fn drain_console(&mut self) -> Vec<String> {
        let buffer = match self.options.console_buffer.as_ref() {
            Some(buffer) => buffer,
            None => return Vec::new(),
        };
        let mut buffer = buffer.lock().unwrap();
        let text = String::from_utf8_lossy(&buffer.bytes).into_owned();
        let truncated = buffer.truncated;
        buffer.bytes.clear();
        buffer.truncated = 0;

        let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
        if truncated > 0 {
            lines.push(format!("… (truncated {truncated} bytes)"));
        }
        lines
    }

    /// Execute a module, loading and executing all dependencies. Run until the task queue is empty.
    pub fn run_module(&mut self, module: Handle<SourceTextModule>) -> EvalResult<()> {
        // Loading, linking, and evaluation should all have a current realm set as some objects
        // needing a realm will be created.
        let promise = self
            .with_initial_realm_stack_frame(module.program_function_ptr().realm_ptr(), |cx| {
                Ok(execute_module(cx, module)?)
            })?;

        self.run_all_tasks()?;

        debug_assert!(!promise.is_pending());

        if let Some(value) = promise.rejected_value() {
            return eval_err!(value.to_handle(*self));
        }

        Ok(())
    }

    pub fn with_initial_realm_stack_frame<T>(
        &mut self,
        realm: HeapPtr<Realm>,
        f: impl FnOnce(Context) -> EvalResult<T>,
    ) -> EvalResult<T> {
        self.vm().debug_assert_stack_empty();

        let push_frame_result = self.vm().push_initial_realm_stack_frame(realm);
        assert!(push_frame_result.is_ok(), "Initial realm frame overflowed stack");

        // Always mark the top of the stack trace under the initial realm frame
        self.vm().mark_stack_trace_top();

        let result = f(*self);

        self.vm().pop_initial_realm_stack_frame();

        result
    }

    pub fn insert_module(
        &mut self,
        cache_key: ModuleCacheKey,
        module: DynModule,
    ) -> AllocResult<()> {
        ModuleCacheField
            .maybe_grow_for_insertion(*self)?
            .insert_without_growing(cache_key.into_heap(), module.to_heap());

        Ok(())
    }

    pub fn alloc_uninit<T>(&self) -> AllocResult<HeapPtr<T>> {
        Heap::alloc_uninit::<T>(*self)
    }

    pub fn alloc_uninit_with_size<T>(&self, size: usize) -> AllocResult<HeapPtr<T>> {
        Heap::alloc_uninit_with_size::<T>(*self, size)
    }

    #[inline]
    pub fn current_realm_ptr(&self) -> HeapPtr<Realm> {
        self.vm
            .as_ref()
            .unwrap()
            .closure()
            .function_ptr()
            .realm_ptr()
    }

    #[inline]
    pub fn current_realm(&self) -> Handle<Realm> {
        self.current_realm_ptr().to_handle()
    }

    /// Return an intrinsic for the current realm.
    #[inline]
    pub fn get_intrinsic_ptr(&self, intrinsic: Intrinsic) -> HeapPtr<ObjectValue> {
        self.current_realm().get_intrinsic_ptr(intrinsic)
    }

    #[inline]
    pub fn get_intrinsic(&self, intrinsic: Intrinsic) -> Handle<ObjectValue> {
        self.current_realm().get_intrinsic(intrinsic)
    }

    /// Whether an object is a particular intrinsic of the current realm.
    #[inline]
    pub fn is_intrinsic(&self, object: HeapPtr<ObjectValue>, intrinsic: Intrinsic) -> bool {
        object.ptr_eq(&self.get_intrinsic_ptr(intrinsic))
    }

    pub fn get_common_shape(&self, common_shape: CommonShape) -> AllocResult<Handle<Shape>> {
        self.current_realm().get_common_shape(*self, common_shape)
    }

    pub fn current_function(&mut self) -> Handle<ObjectValue> {
        self.vm().closure().to_handle().into()
    }

    pub fn current_new_target(&mut self) -> Option<Handle<ObjectValue>> {
        let new_target_index = self.vm().closure().function().new_target_index();
        if let Some(index) = new_target_index {
            let new_target = self.vm().get_register_at_index(index);
            if new_target.is_undefined() {
                return None;
            }

            debug_assert!(new_target.is_object());
            Some(new_target.as_object().to_handle())
        } else {
            None
        }
    }

    pub fn global_symbol_registry(&self) -> HeapPtr<GlobalSymbolRegistryMap> {
        self.global_symbol_registry
    }

    pub fn global_symbol_registry_field(&mut self) -> GlobalSymbolRegistryField {
        GlobalSymbolRegistryField
    }

    /// Returns the current unix time in milliseconds, which may be mocked.
    pub fn current_unix_time_millis(&self) -> u128 {
        if let Some(mocked_unix_time_nanos) = self.mocked_unix_time_nanos {
            mocked_unix_time_nanos / (NANOSECONDS_IN_ONE_MILLISECOND as u128)
        } else {
            get_current_unix_time_millis()
        }
    }

    /// Returns the current unix time in nanoseconds, which may be mocked.
    pub fn current_unix_time_nanos(&self) -> u128 {
        if let Some(mocked_unix_time_nanos) = self.mocked_unix_time_nanos {
            mocked_unix_time_nanos
        } else {
            get_current_unix_time_nanos()
        }
    }

    pub fn temporal_provider(&self) -> &CompiledTzdbProvider {
        &self.temporal_provider
    }

    pub fn print_or_add_to_dump_buffer(&self, str: &str) {
        if let Some(mut buffer) = self.options.dump_buffer() {
            if !buffer.is_empty() {
                buffer.push('\n');
            }

            buffer.push_str(str);
        } else {
            println!("{str}");
        }
    }

    #[inline]
    pub fn alloc_string_ptr(&mut self, str: &str) -> EvalResult<HeapPtr<FlatString>> {
        FlatString::from_wtf8(*self, str.as_bytes())
    }

    #[inline]
    pub fn alloc_static_string_ptr(
        &mut self,
        str: &'static str,
    ) -> AllocResult<HeapPtr<FlatString>> {
        // Assumes that all static strings are less than the maximum string length
        Ok(must_a!(self.alloc_string_ptr(str)))
    }

    #[inline]
    pub fn alloc_wtf8_string_ptr(&mut self, str: &Wtf8String) -> EvalResult<HeapPtr<FlatString>> {
        FlatString::from_wtf8(*self, str.as_bytes())
    }

    #[inline]
    pub fn alloc_wtf8_str_ptr(&mut self, str: &Wtf8Str) -> EvalResult<HeapPtr<FlatString>> {
        FlatString::from_wtf8(*self, str.as_bytes())
    }

    #[inline]
    pub fn alloc_static_wtf8_str_ptr(
        &mut self,
        str: &'static Wtf8Str,
    ) -> AllocResult<HeapPtr<FlatString>> {
        // Assumes that all static strings are less than the maximum string length
        Ok(must_a!(self.alloc_wtf8_str_ptr(str)))
    }

    #[inline]
    pub fn alloc_string(&mut self, str: &str) -> EvalResult<Handle<StringValue>> {
        Ok(self.alloc_string_ptr(str)?.as_string().to_handle())
    }

    #[inline]
    pub fn alloc_static_string(&mut self, str: &'static str) -> AllocResult<Handle<StringValue>> {
        Ok(self.alloc_static_string_ptr(str)?.as_string().to_handle())
    }

    #[inline]
    pub fn alloc_flat_string(&mut self, str: &str) -> EvalResult<Handle<FlatString>> {
        Ok(self.alloc_string_ptr(str)?.to_handle())
    }

    #[inline]
    pub fn alloc_wtf8_string(&mut self, str: &Wtf8String) -> EvalResult<Handle<FlatString>> {
        Ok(self.alloc_wtf8_string_ptr(str)?.to_handle())
    }

    #[inline]
    pub fn alloc_wtf8_str(&mut self, str: &Wtf8Str) -> EvalResult<Handle<FlatString>> {
        Ok(self.alloc_wtf8_str_ptr(str)?.to_handle())
    }

    #[inline]
    pub fn undefined(&self) -> Handle<Value> {
        Handle::<Value>::from_fixed_non_heap_ptr(&self.undefined)
    }

    #[inline]
    pub fn null(&self) -> Handle<Value> {
        Handle::<Value>::from_fixed_non_heap_ptr(&self.null)
    }

    #[inline]
    pub fn empty(&self) -> Handle<Value> {
        Handle::<Value>::from_fixed_non_heap_ptr(&self.empty)
    }

    #[inline]
    pub fn bool(&self, value: bool) -> Handle<Value> {
        if value {
            Handle::<Value>::from_fixed_non_heap_ptr(&self.true_)
        } else {
            Handle::<Value>::from_fixed_non_heap_ptr(&self.false_)
        }
    }

    #[inline]
    pub fn zero(&self) -> Handle<Value> {
        Handle::<Value>::from_fixed_non_heap_ptr(&self.zero)
    }

    #[inline]
    pub fn one(&self) -> Handle<Value> {
        Handle::<Value>::from_fixed_non_heap_ptr(&self.one)
    }

    #[inline]
    pub fn negative_one(&self) -> Handle<Value> {
        Handle::<Value>::from_fixed_non_heap_ptr(&self.negative_one)
    }

    #[inline]
    pub fn nan(&self) -> Handle<Value> {
        Handle::<Value>::from_fixed_non_heap_ptr(&self.nan)
    }

    /// The canonical one-code-unit string for `code_unit`, from
    /// the Latin-1 cache when possible. Allocates (and caches) on
    /// first use of a code unit. Returns a raw Value so hot
    /// callers do not accumulate handle slots per call; the
    /// cached string is rooted by the cache itself.
    pub fn single_char_value(&mut self, code_unit: u16) -> AllocResult<Value> {
        if let Some(cached) = self
            .single_char_strings
            .get(code_unit as usize)
            .and_then(|slot| *slot)
        {
            return Ok(Value::from(cached.as_string()));
        }
        crate::handle_scope_guard!(*self);
        let string = FlatString::from_code_unit(*self, code_unit)?;
        if (code_unit as usize) < self.single_char_strings.len() {
            // The cache lives in the (unmoving) ContextCell and
            // `string` is handle-rooted, so storing its current
            // pointer after the allocation is safe.
            self.single_char_strings[code_unit as usize] = Some(*string);
        }
        Ok(*string.as_value())
    }

    pub fn single_char_string(&mut self, code_unit: u16) -> AllocResult<Handle<StringValue>> {
        Ok(self.single_char_value(code_unit)?.as_string().to_handle())
    }

    #[inline]
    pub fn smi<T: Numeric>(&self, value: T) -> Handle<Value> {
        Value::smi(value).to_handle(*self)
    }

    #[inline]
    pub fn number<T: Numeric>(&self, value: T) -> Handle<Value> {
        Value::number(value).to_handle(*self)
    }

    /// Visit all heap roots for a garbage collection. This optionally visits pointers that are
    /// guaranteed to be in the permanent semispace.
    pub fn visit_roots_for_gc(&mut self, gc: &mut GarbageCollector) {
        self.visit_common_roots(gc);
        self.visit_post_initialization_roots(gc);

        // Only need to visit permanent roots if growing the heap, otherwise permanent space is
        // guaranteed to not move and .
        if gc.is_resizing() {
            self.visit_permanent_roots(gc);
        }
    }

    /// Visit all heap roots that are needed for heap serialization. This includes all pointers to
    /// the permanent semispace.
    pub fn visit_roots_for_serialization(&mut self, visitor: &mut impl HeapVisitor) {
        // The regexp compile cache points into the non-permanent
        // heap and is not serialized; drop it so no stale entry
        // survives a serialize/deserialize cycle.
        self.regexp_compile_cache.clear();
        self.for_in_enum_cache.clear();
        self.single_char_strings.fill(None);
        self.visit_common_roots(visitor);
        self.visit_permanent_roots(visitor);

        // Intentionally do not need to visit_post_initialization_roots
    }

    /// Visit all heap roots that should always be visited.
    fn visit_common_roots(&mut self, visitor: &mut impl HeapVisitor) {
        self.shapes.visit_common_roots(visitor);
        visitor.visit_pointer(&mut self.global_symbol_registry);
        self.interned_strings.visit_roots(visitor);
        visitor.visit_pointer(&mut self.modules);
    }

    /// Visit all heap roots that are guaranteed to point to the permanent semispace.
    fn visit_permanent_roots(&mut self, visitor: &mut impl HeapVisitor) {
        self.names.visit_roots(visitor);
        self.symbols.visit_roots(visitor);
        self.shapes.visit_permanent_roots(visitor);
        visitor.visit_pointer(&mut self.initial_realm);

        visitor.visit_pointer(&mut self.default_named_properties_array);
        visitor.visit_pointer(&mut self.default_named_properties_map);
        visitor.visit_pointer(&mut self.default_array_properties);
    }

    /// Visit all heap roots that can only actually contain roots after the context has been
    /// initialized.
    fn visit_post_initialization_roots(&mut self, visitor: &mut impl HeapVisitor) {
        self.heap.visit_roots(visitor);
        self.task_queue.visit_roots(visitor);

        if let Some(vm) = &mut self.vm {
            vm.visit_roots(visitor);
        }

        if let Some(main) = &mut self.embed_main {
            visitor.visit_value(main);
        }

        for (pattern, _, compiled) in &mut self.regexp_compile_cache {
            visitor.visit_pointer(pattern);
            visitor.visit_pointer(compiled);
        }

        for entry in &mut self.for_in_enum_cache {
            entry.visit_roots(visitor);
        }

        for string in self.single_char_strings.iter_mut().flatten() {
            visitor.visit_pointer(string);
        }
    }

    /// Repair JIT weak tables after a moving collection has copied
    /// every live item (forwarding pointers still readable). See
    /// GarbageCollector::resolve_weak_address.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub fn fix_jit_weak_tables(&mut self, gc: &GarbageCollector) {
        if let Some(vm) = &mut self.vm {
            vm.fix_jit_weak_tables(gc);
        }
    }

    #[cfg(feature = "gc_stress_test")]
    pub fn enable_gc_stress_test(&mut self) {
        self.heap.gc_stress_test = true;
    }
}

impl Deref for Context {
    type Target = ContextCell;

    fn deref(&self) -> &Self::Target {
        unsafe { self.ptr.as_ref() }
    }
}

impl DerefMut for Context {
    fn deref_mut(&mut self) -> &mut Self::Target {
        unsafe { self.ptr.as_mut() }
    }
}

pub struct ContextBuilder {
    options: Option<Rc<Options>>,
    mocked_unix_time_nanos: Option<u128>,
}

impl ContextBuilder {
    pub fn new() -> Self {
        Self { options: None, mocked_unix_time_nanos: None }
    }

    pub fn build(self) -> AllocResult<Context> {
        // Create default options if none were provided
        let options = self.options.unwrap_or_else(|| Rc::new(Options::default()));

        // Create default realm if one was not provided
        let mut cx = Context::new(options)?;

        cx.mocked_unix_time_nanos = self.mocked_unix_time_nanos;

        Ok(cx)
    }

    pub fn set_options(mut self, options: Rc<Options>) -> Self {
        self.options = Some(options);
        self
    }

    pub fn mock_unix_time_nanos(mut self, time: u128) -> Self {
        self.mocked_unix_time_nanos = Some(time);
        self
    }
}

/// Modules are cached by their canonical path and import attributes.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct HeapModuleCacheKey {
    path: HeapPtr<FlatString>,
    attributes: Option<HeapPtr<ImportAttributes>>,
}

#[derive(Clone, Copy)]
pub struct ModuleCacheKey {
    path: Handle<FlatString>,
    attributes: Option<Handle<ImportAttributes>>,
}

impl ModuleCacheKey {
    pub fn new(path: Handle<FlatString>, attributes: Option<Handle<ImportAttributes>>) -> Self {
        Self { path, attributes }
    }

    pub fn into_heap(self) -> HeapModuleCacheKey {
        HeapModuleCacheKey::new(*self.path, self.attributes.map(|attr| *attr))
    }
}

impl HeapModuleCacheKey {
    pub fn new(path: HeapPtr<FlatString>, attributes: Option<HeapPtr<ImportAttributes>>) -> Self {
        Self { path, attributes }
    }
}

impl Hash for HeapModuleCacheKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Attributes are intentionally not included in hash
        self.path.hash(state);
    }
}

impl_hash_map_instance!(ModuleCacheMap, HeapModuleCacheKey, HeapDynModule, HashDosResistantHasher);

pub struct ModuleCacheField;

impl BsHashMapField<ModuleCacheMap> for ModuleCacheField {
    fn get(&self, cx: Context) -> HeapPtr<ModuleCacheMap> {
        cx.modules
    }

    fn set_new(
        &mut self,
        mut cx: Context,
        capacity: usize,
    ) -> AllocResult<HeapPtr<ModuleCacheMap>> {
        let map = ModuleCacheMap::new(cx, capacity)?;
        cx.modules = map;
        Ok(map)
    }
}

impl HeapItem for ModuleCacheMap {
    fn byte_size(map: HeapPtr<Self>) -> usize {
        Self::calculate_size_in_bytes(map.capacity())
    }

    fn visit_pointers(mut map: HeapPtr<Self>, visitor: &mut impl HeapVisitor) {
        map.visit_map_pointers(visitor);

        for (cache_key, module) in map.iter_mut_gc_unsafe() {
            visitor.visit_pointer(&mut cache_key.path);
            visitor.visit_pointer_opt(&mut cache_key.attributes);
            module.visit_pointers(visitor);
        }
    }
}

impl_hash_map_instance!(
    GlobalSymbolRegistryMap,
    HeapPtr<FlatString>,
    HeapPtr<SymbolValue>,
    FastHasher
);

pub struct GlobalSymbolRegistryField;

impl BsHashMapField<GlobalSymbolRegistryMap> for GlobalSymbolRegistryField {
    fn get(&self, cx: Context) -> HeapPtr<GlobalSymbolRegistryMap> {
        cx.global_symbol_registry
    }

    fn set_new(
        &mut self,
        mut cx: Context,
        capacity: usize,
    ) -> AllocResult<HeapPtr<GlobalSymbolRegistryMap>> {
        let map = GlobalSymbolRegistryMap::new(cx, capacity)?;
        cx.global_symbol_registry = map;
        Ok(map)
    }
}

impl HeapItem for GlobalSymbolRegistryMap {
    fn byte_size(map: HeapPtr<Self>) -> usize {
        Self::calculate_size_in_bytes(map.capacity())
    }

    fn visit_pointers(mut map: HeapPtr<Self>, visitor: &mut impl HeapVisitor) {
        map.visit_map_pointers(visitor);

        for (key, value) in map.iter_mut_gc_unsafe() {
            visitor.visit_pointer(key);
            visitor.visit_pointer(value);
        }
    }
}
