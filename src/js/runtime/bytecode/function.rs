use std::ops::Range;

use bitflags::bitflags;

use crate::{
    common::graphviz::DotGraphBuilder,
    extend_object, must_a,
    parser::loc::Pos,
    runtime::{
        Context, EvalResult, Handle, HeapItemKind, HeapPtr, PropertyDescriptor, PropertyKey, Realm,
        Value,
        abstract_operations::define_property_or_throw,
        alloc_error::AllocResult,
        bytecode::{
            cache::CacheArray,
            constant_table::ConstantTable,
            exception_handlers::ExceptionHandlers,
            graphviz::bytecode_function_to_dot_graph,
            instruction::{InstructionIterator, debug_format_instructions},
            source_map::BytecodeSourceMap,
        },
        collections::{InlineArray, VecInstance, array::ByteArray},
        common_shapes::CommonShape,
        debug_print::{DebugPrint, DebugPrintMode, DebugPrinter},
        function::{set_function_length, set_simple_function_name},
        gc::{HeapItem, HeapVisitor},
        global_object::GlobalObject,
        intrinsics::{
            async_generator_prototype::AsyncGeneratorPrototype,
            generator_prototype::GeneratorPrototype, rust_runtime::RuntimeFunctionId,
        },
        object_value::{ObjectValue, VirtualObject},
        ordinary_object::{
            ObjectBuilder, OrdinaryObject, init_object_fields, ordinary_create_data_property,
            ordinary_define_own_property, ordinary_delete, ordinary_get, ordinary_get_own_property,
            ordinary_has_property, ordinary_own_property_keys, ordinary_set,
        },
        property::{Property, PropertyFlags},
        rust_vtables::extract_virtual_object_vtable,
        scope::Scope,
        shape::{Shape, TransitionResult},
        source_file::SourceFile,
        string_value::StringValue,
        transitions::PropertyLocation,
    },
};

extend_object! {
    /// A closure is a pair of a function and its scope. Represents the instantiation of a
    /// function's bytecode "template" in a particular scope, and is the callable object.
    pub struct ClosureObject {
        function: HeapPtr<BytecodeFunction>,
        scope: HeapPtr<Scope>,
    }
}

/// Byte offsets of the closure's function/scope fields, for JIT
/// generated code (inline closure allocation and alloc-site guards).
pub(crate) const CLOSURE_FUNCTION_OFFSET: usize = std::mem::offset_of!(ClosureObject, function);
pub(crate) const CLOSURE_SCOPE_OFFSET: usize = std::mem::offset_of!(ClosureObject, scope);

/// Byte offsets of BytecodeFunction fields read by JIT generated
/// code when it pushes a callee frame inline (chain call) or
/// restores the caller stack pointer on a chained return.
pub(crate) const FUNCTION_CONSTANT_TABLE_OFFSET: usize =
    std::mem::offset_of!(BytecodeFunction, constant_table);
pub(crate) const FUNCTION_CACHES_OFFSET: usize = std::mem::offset_of!(BytecodeFunction, caches);
pub(crate) const FUNCTION_NUM_REGISTERS_OFFSET: usize =
    std::mem::offset_of!(BytecodeFunction, num_registers);

impl ClosureObject {
    fn new_with_common_shape(
        cx: Context,
        function: Handle<BytecodeFunction>,
        scope: Handle<Scope>,
        shape: CommonShape,
        mut realm: Handle<Realm>,
    ) -> AllocResult<Handle<ClosureObject>> {
        let mut object = ObjectBuilder::<ClosureObject>::new(cx)
            .shape(realm.get_common_shape(cx, shape)?)
            .build()?;

        object.function = *function;
        object.scope = *scope;

        Ok(object.to_handle())
    }

    pub fn new(
        cx: Context,
        function: Handle<BytecodeFunction>,
        scope: Handle<Scope>,
        realm: Handle<Realm>,
    ) -> AllocResult<Handle<ClosureObject>> {
        let is_constructor = function.is_constructor();
        let shape = if is_constructor {
            CommonShape::ConstructorClosure
        } else {
            CommonShape::Closure
        };

        // length/name/prototype are declared by the common shape at external
        // locations but materialized lazily on first property access.
        Self::new_with_common_shape(cx, function, scope, shape, realm)
    }

    pub fn new_async(
        cx: Context,
        function: Handle<BytecodeFunction>,
        scope: Handle<Scope>,
        realm: Handle<Realm>,
    ) -> AllocResult<Handle<ClosureObject>> {
        Self::new_with_common_shape(cx, function, scope, CommonShape::AsyncClosure, realm)
    }

    pub fn new_generator(
        cx: Context,
        function: Handle<BytecodeFunction>,
        scope: Handle<Scope>,
        realm: Handle<Realm>,
    ) -> AllocResult<Handle<ClosureObject>> {
        Self::new_with_common_shape(cx, function, scope, CommonShape::GeneratorClosure, realm)
    }

    pub fn new_async_generator(
        cx: Context,
        function: Handle<BytecodeFunction>,
        scope: Handle<Scope>,
        realm: Handle<Realm>,
    ) -> AllocResult<Handle<ClosureObject>> {
        Self::new_with_common_shape(cx, function, scope, CommonShape::AsyncGeneratorClosure, realm)
    }

    pub fn new_with_proto(
        cx: Context,
        function: Handle<BytecodeFunction>,
        scope: Handle<Scope>,
        prototype: Handle<ObjectValue>,
    ) -> AllocResult<Handle<ClosureObject>> {
        let mut object = ObjectBuilder::<ClosureObject>::new(cx)
            .proto(prototype)
            .build()?;

        object.function = *function;
        object.scope = *scope;

        let closure = object.to_handle();
        Self::define_common_properties(cx, closure, function, cx.current_realm())?;

        Ok(closure)
    }

    /// Create a closure object without the `name` or `length` properties. These must be set by the
    /// caller if they are needed.
    pub fn new_without_properties(
        cx: Context,
        function: Handle<BytecodeFunction>,
        scope: Handle<Scope>,
        prototype: Option<Handle<ObjectValue>>,
    ) -> AllocResult<Handle<ClosureObject>> {
        let mut object = ObjectBuilder::<ClosureObject>::new(cx)
            .optional_proto(prototype)
            .build()?;

        object.function = *function;
        object.scope = *scope;

        // Does not need the `name` and `length` properties as these will be set by caller
        Ok(object.to_handle())
    }

    /// The common shape for a closure of this function, by its flags.
    pub fn common_shape_for(function: HeapPtr<BytecodeFunction>) -> CommonShape {
        if function.is_generator() && function.is_async() {
            CommonShape::AsyncGeneratorClosure
        } else if function.is_generator() {
            CommonShape::GeneratorClosure
        } else if function.is_async() {
            CommonShape::AsyncClosure
        } else if function.is_constructor() {
            CommonShape::ConstructorClosure
        } else {
            CommonShape::Closure
        }
    }

    /// Initialize a freshly allocated lazy closure. No allocation; the
    /// caller re-reads function/scope/shape from rooted locations after
    /// allocating, so no handles are needed on the creation fast path.
    pub fn init_lazy(
        &mut self,
        cx: Context,
        shape: HeapPtr<Shape>,
        function: HeapPtr<BytecodeFunction>,
        scope: HeapPtr<Scope>,
    ) {
        init_object_fields(cx, HeapPtr::from_ptr(self as *mut Self).cast(), shape);
        self.function = function;
        self.scope = scope;
    }

    pub fn init_extra_fields(
        &mut self,
        function: HeapPtr<BytecodeFunction>,
        scope: HeapPtr<Scope>,
    ) {
        self.function = function;
        self.scope = scope;
    }

    #[inline]
    pub fn function_ptr(&self) -> HeapPtr<BytecodeFunction> {
        self.function
    }

    pub fn set_function(&mut self, function: HeapPtr<BytecodeFunction>) {
        self.function = function;
    }

    #[inline]
    pub fn function(&self) -> Handle<BytecodeFunction> {
        self.function.to_handle()
    }

    #[inline]
    pub fn scope_ptr(&self) -> HeapPtr<Scope> {
        self.scope
    }

    #[inline]
    pub fn global_object(&self) -> Handle<GlobalObject> {
        self.function_ptr().realm_ptr().global_object()
    }

    #[inline]
    pub fn realm_ptr(&self) -> HeapPtr<Realm> {
        self.function_ptr().realm_ptr()
    }

    #[inline]
    pub fn realm(&self) -> Handle<Realm> {
        self.function_ptr().realm()
    }

    /// Each constructor function has a `prototype` property with an object that points back to the
    /// constructor function with its `constructor` property.
    fn new_constructor_prototype_property_object(
        cx: Context,
        constructor: Handle<ClosureObject>,
        mut realm: Handle<Realm>,
    ) -> AllocResult<Handle<ObjectValue>> {
        let proto_shape = realm.get_common_shape(cx, CommonShape::ConstructorPrototype)?;
        let mut prototype = ObjectBuilder::<ObjectValue>::new(cx)
            .shape(proto_shape)
            .build()?
            .to_handle();
        prototype.init_inline_properties(&[constructor.as_value()]);

        Ok(prototype)
    }

    /// Define the common properties of all functions - `name`, `length`, and `prototype` if
    /// this is a constructor.
    fn define_common_properties(
        cx: Context,
        closure: Handle<ClosureObject>,
        function: Handle<BytecodeFunction>,
        realm: Handle<Realm>,
    ) -> AllocResult<()> {
        set_function_length(cx, closure.into(), function.function_length())?;

        // Default to the empty string if a name was not provided
        let name = if let Some(name) = function.name {
            name.to_handle()
        } else {
            cx.names.empty_string().as_string()
        };
        set_simple_function_name(cx, closure.into(), name)?;

        // MakeConstructor (https://tc39.es/ecma262/#sec-makeconstructor)
        if function.is_constructor() {
            let prototype = Self::new_constructor_prototype_property_object(cx, closure, realm)?;

            let desc =
                PropertyDescriptor::data(prototype.into(), PropertyFlags::empty().writable());
            must_a!(define_property_or_throw(cx, closure.into(), cx.names.prototype(), desc));
        }

        Ok(())
    }
}

impl Handle<ClosureObject> {
    /// Set the function name for this closure if the function name was not set when the closure
    /// was first created.
    ///
    /// Performs a raw set of the property, overwriting the previous value even though it was not
    /// writable. This will preserve the order of the properties, as the function name was initially
    /// added but defaulted to the empty string.
    pub fn set_lazy_function_name(
        &mut self,
        cx: Context,
        name: Handle<StringValue>,
    ) -> AllocResult<()> {
        let property = Property::data(name.into(), PropertyFlags::empty().configurable());
        self.as_object().set_property(cx, cx.names.name(), property)
    }
}

impl Handle<ClosureObject> {
    /// Whether this closure's shape declares lazy properties that have not
    /// been materialized into external storage yet.
    #[inline]
    pub fn has_lazy_properties(&self) -> bool {
        self.shape_ptr().has_lazy_properties()
    }

    /// Materialize the lazy `length`/`name`/`prototype` properties declared
    /// by this closure's common shape into the named properties array, then
    /// transition to the equivalent non-lazy shape. No-op if already
    /// materialized.
    ///
    /// Semantics are exactly as if the properties had been defined at
    /// creation: the shape already declares them (in creation order, with
    /// their attributes), so own-key order, descriptors, configurability,
    /// and extensibility checks are unchanged. Every path that could read
    /// the slots, cache their locations, or mutate the property set must
    /// call this first: the VirtualObject methods below, raw
    /// set/remove/enter-map-mode in ObjectValue, and the cache/JIT fill
    /// paths (which instead refuse to cache lazy shapes, so the generic
    /// path materializes). Slots already holding a non-undefined value are
    /// kept: a closure built by defining length/name eagerly (builtins,
    /// class constructors) can land on the same flagged shape with its
    /// values already stored, since explicit writes materialize first and
    /// therefore an undefined slot in a flagged shape is always unfilled.
    pub fn materialize_lazy_properties(&mut self, cx: Context) -> AllocResult<()> {
        if !self.has_lazy_properties() {
            return Ok(());
        }

        #[derive(Clone, Copy, PartialEq)]
        enum LazyProperty {
            Length,
            Name,
            Prototype,
        }

        // Collect the lazy definitions (property, external index) up front.
        // The allocations below may move the shape and the key strings, so
        // neither may be used after them, but the definitions stay the same.
        let shape = self.shape_ptr();
        debug_assert!(!shape.is_map_mode());
        let mut lazy_defs = [(LazyProperty::Length, 0); 3];
        let mut num_lazy_defs = 0;
        let mut num_external = 0;
        for def in shape.property_definitions_slice() {
            if let PropertyLocation::ExternalArray { index } = def.location {
                num_external = num_external.max(index as usize + 1);
                let property = if def.key == *cx.names.length() {
                    LazyProperty::Length
                } else if def.key == *cx.names.name() {
                    LazyProperty::Name
                } else if def.key == *cx.names.prototype() {
                    LazyProperty::Prototype
                } else {
                    continue;
                };
                lazy_defs[num_lazy_defs] = (property, index as usize);
                num_lazy_defs += 1;
            }
        }

        // Create the prototype object first if it is still unfilled; it is
        // the only default value that allocates.
        let mut prototype_value: Option<Handle<Value>> = None;
        for &(property, index) in &lazy_defs[..num_lazy_defs] {
            if property != LazyProperty::Prototype || self.external_slot_is_filled(index) {
                continue;
            }
            let function = self.function();
            let realm = function.realm();
            let prototype = if function.is_generator() && function.is_async() {
                AsyncGeneratorPrototype::new_prototype_property_object(cx, realm)?
            } else if function.is_generator() {
                GeneratorPrototype::new_prototype_property_object(cx, realm)?
            } else {
                debug_assert!(function.is_constructor());
                ClosureObject::new_constructor_prototype_property_object(cx, *self, realm)?
            };
            prototype_value = Some(prototype.as_value());
        }

        // Grow the named properties array to cover every declared external
        // location, padding with undefined (unfilled lazy slots and any
        // locations a bypassing transition may have declared).
        let mut object = self.as_object().to_handle();
        if object.named_properties_array().len() < num_external {
            if object.named_properties_array().len() == 0 {
                // Common case: one allocation sized for the lazy properties
                // plus room for a couple of user properties.
                let capacity = num_external.max(4);
                let mut array = crate::runtime::collections::vec::ValueVec::new(cx, capacity)?;
                array.set_len(num_external);
                for slot in array.as_mut_slice() {
                    *slot = Value::undefined();
                }
                object.set_named_properties_array(array);
            } else {
                while object.named_properties_array().len() < num_external {
                    object.push_named_array_property(cx, cx.undefined())?;
                }
            }
        }

        // Fill unfilled lazy slots with their creation-time defaults.
        for &(property, index) in &lazy_defs[..num_lazy_defs] {
            if self.external_slot_is_filled(index) {
                continue;
            }
            let value = match property {
                LazyProperty::Length => Value::number(self.function_ptr().function_length()),
                LazyProperty::Name => match self.function().name() {
                    Some(name) => *name.as_value(),
                    None => *cx.names.empty_string().as_string().as_value(),
                },
                LazyProperty::Prototype => {
                    *prototype_value.expect("prototype object created above")
                }
            };
            self.as_object().named_properties_array().as_mut_slice()[index] = value;
        }

        // Values are stored; now clear the lazy flag via shape transition.
        // If this allocation fails the closure stays flagged with filled
        // slots and a retry only redoes the transition.
        let mut shape = self.as_object().shape();
        match shape.materialize_lazy_properties(cx)? {
            TransitionResult::Transitioned(new_shape) => {
                self.as_object().set_shape(new_shape);
            }
            TransitionResult::EnterMapMode => {
                self.as_object().enter_map_mode_raw(cx)?;
            }
        }

        Ok(())
    }

    /// The value of a lazy `length`/`name` property without materializing:
    /// the stored slot if already filled (eagerly-defined builtins can
    /// share the flagged shape), otherwise the creation-time default.
    /// Returns None for other keys (including `prototype`, whose identity
    /// requires materializing) and when not lazy.
    pub fn lazy_length_or_name_value(
        &self,
        cx: Context,
        key: PropertyKey,
    ) -> Option<Handle<Value>> {
        if !self.has_lazy_properties() {
            return None;
        }
        let is_length = key == *cx.names.length();
        if !is_length && key != *cx.names.name() {
            return None;
        }
        let shape = self.shape_ptr();
        let def = shape.lookup_own_property(key)?;
        if let PropertyLocation::ExternalArray { index } = def.location
            && self.external_slot_is_filled(index as usize)
        {
            let value = self.as_object().named_properties_array().as_slice()[index as usize];
            return Some(value.to_handle(cx));
        }
        if is_length {
            Some(cx.number(self.function_ptr().function_length()))
        } else {
            match self.function().name() {
                Some(name) => Some(name.as_value()),
                None => Some(cx.names.empty_string().as_string().as_value()),
            }
        }
    }

    fn external_slot_is_filled(&self, index: usize) -> bool {
        if self.as_object().named_properties_map_opt().is_some() {
            return false;
        }
        let array = self.as_object().named_properties_array();
        array.len() > index && !array.as_slice()[index].is_undefined()
    }
}

/// Materialize lazy closure properties if `object` is a closure whose shape
/// still declares them. Used by raw ObjectValue mutation paths that bypass
/// the VirtualObject dispatch.
pub fn materialize_lazy_closure_properties(
    cx: Context,
    object: Handle<ObjectValue>,
) -> AllocResult<()> {
    if object.shape_ptr().has_lazy_properties() {
        debug_assert!(object.is::<ClosureObject>());
        let mut closure = object.cast::<ClosureObject>();
        closure.materialize_lazy_properties(cx)?;
    }
    Ok(())
}

impl ClosureObject {
    pub const VIRTUAL_OBJECT_VTABLE: *const () = extract_virtual_object_vtable::<Self>();
}

impl VirtualObject for Handle<ClosureObject> {
    fn as_ordinary_object(&self) -> Handle<OrdinaryObject> {
        self.cast()
    }

    // Mutations materialize first, so delete/redefine and non-writable
    // length/name semantics are exactly the ordinary ones. Pure reads of
    // length/name/keys synthesize from the shape and BytecodeFunction
    // without allocating; prototype reads materialize for identity.
    // Materialization is unobservable (no user code runs) apart from
    // allocation.

    fn get_own_property(
        &self,
        cx: Context,
        key: Handle<PropertyKey>,
    ) -> EvalResult<Option<Property>> {
        // length/name descriptors are synthesized without materializing;
        // prototype (identity) and all other keys go through materialize
        // only if the key is a lazy definition.
        if let Some(value) = self.lazy_length_or_name_value(cx, *key) {
            let shape = self.shape_ptr();
            let def = shape.lookup_own_property(*key).unwrap();
            return Ok(Some(Property::data(value, def.attributes)));
        }
        let mut closure = *self;
        if closure.has_lazy_properties() && closure.shape_ptr().lookup_own_property(*key).is_some()
        {
            closure.materialize_lazy_properties(cx)?;
        }
        Ok(ordinary_get_own_property(cx, closure.as_object().to_handle(), key))
    }

    fn define_own_property(
        &mut self,
        cx: Context,
        key: Handle<PropertyKey>,
        desc: PropertyDescriptor,
    ) -> EvalResult<bool> {
        self.materialize_lazy_properties(cx)?;
        ordinary_define_own_property(cx, self.as_object().to_handle(), key, desc)
    }

    fn create_data_property(
        &mut self,
        cx: Context,
        key: Handle<PropertyKey>,
        value: Handle<Value>,
    ) -> EvalResult<bool> {
        self.materialize_lazy_properties(cx)?;
        ordinary_create_data_property(cx, self.as_object().to_handle(), key, value)
    }

    fn has_property(&self, cx: Context, key: Handle<PropertyKey>) -> EvalResult<bool> {
        // Shape definitions answer own presence; prototype walk does not
        // read lazy slots. No materialization needed.
        ordinary_has_property(cx, self.as_object().to_handle(), key)
    }

    fn get(
        &self,
        cx: Context,
        key: Handle<PropertyKey>,
        receiver: Handle<Value>,
    ) -> EvalResult<Handle<Value>> {
        if let Some(value) = self.lazy_length_or_name_value(cx, *key) {
            return Ok(value);
        }
        // ordinary_get resolves own properties through get_own_property
        // above, which materializes only for a lazy prototype read.
        ordinary_get(cx, self.as_object().to_handle(), key, receiver)
    }

    fn set(
        &mut self,
        cx: Context,
        key: Handle<PropertyKey>,
        value: Handle<Value>,
        receiver: Handle<Value>,
    ) -> EvalResult<bool> {
        self.materialize_lazy_properties(cx)?;
        ordinary_set(cx, self.as_object().to_handle(), key, value, receiver)
    }

    fn delete(&mut self, cx: Context, key: Handle<PropertyKey>) -> EvalResult<bool> {
        self.materialize_lazy_properties(cx)?;
        ordinary_delete(cx, self.as_object().to_handle(), key)
    }

    fn own_property_keys(&self, cx: Context) -> EvalResult<Vec<Handle<Value>>> {
        // Keys come from shape definitions and array properties; lazy
        // values are not read.
        Ok(ordinary_own_property_keys(cx, self.as_object().to_handle())?)
    }
}

impl HeapItem for ClosureObject {
    fn byte_size(closure: HeapPtr<Self>) -> usize {
        closure.object_byte_size()
    }

    fn visit_pointers(mut closure: HeapPtr<Self>, visitor: &mut impl HeapVisitor) {
        closure.visit_object_pointers(visitor);
        visitor.visit_pointer(&mut closure.function);
        visitor.visit_pointer(&mut closure.scope);
    }
}

bitflags! {
    pub struct BytecodeFunctionFlags: u8 {
        /// Whether this function is in strict mode.
        const IS_STRICT = 1 << 0;
        /// Whether this function is a constructor.
        const IS_CONSTRUCTOR = 1 << 1;
        /// Whether this function is a class constructor.
        const IS_CLASS_CONSTRUCTOR = 1 << 2;
        /// Whether this function is a base class constructor. If this function is a constructor but
        /// not a base constructor then it must be a derived constructor.
        const IS_BASE_CONSTRUCTOR = 1 << 3;
        /// Whether this function is async (either an async or async generator function).
        const IS_ASYNC = 1 << 4;
        /// Whether this function is a generator (either a generator or async generator function).
        const IS_GENERATOR = 1 << 5;
        /// Whether the bytecode of this function is only to be generated, see `bytecode::lazy`.
        const IS_STUB = 1 << 6;
        /// Whether generated code may create closures of this stub.
        const IS_STUB_IN_CODE = 1 << 7;
    }
}

/// The bytecode representation of a function. This is the "template" containing all the statically
/// known information about a function. Cannot be called directly - must be first be combined with
/// a runtime scope to create a closure.
#[repr(C)]
pub struct BytecodeFunction {
    shape: HeapPtr<Shape>,
    /// Constants referenced by the function (or raw jump offsets)
    constant_table: Option<HeapPtr<ConstantTable>>,
    /// Exception handlers in this function.
    exception_handlers: Option<HeapPtr<ExceptionHandlers>>,
    /// Array of all caches needed by the function, or None if the function needs no caches.
    caches: Option<HeapPtr<CacheArray>>,
    /// The realm this function was defined in.
    realm: HeapPtr<Realm>,
    /// Number of local registers (and temporaries) needed by the function.
    num_registers: u32,
    /// Number of parameters to the function, not counting the rest parameter.
    num_parameters: u32,
    /// Value of the `length` property
    function_length: u32,
    /// Estimated number of own properties needed if this function is called as a constructor.
    estimated_num_properties: u8,
    /// Flags for various properties of the function.
    flags: BytecodeFunctionFlags,
    /// Index of the new.target register, if a new.target is needed.
    new_target_index: Option<u32>,
    /// Name of the function, used for debugging and the `name` property of non-runtime functions.
    name: Option<HeapPtr<StringValue>>,
    /// Source file this function was defined in. None if there is no source file, like for builtins
    source_file: Option<HeapPtr<SourceFile>>,
    /// The source map that maps from bytecode offsets to source code positions. None if there is
    /// no source file, like for builtins.
    ///
    /// `source_map` is None iff `source_file` is None
    source_map: Option<HeapPtr<ByteArray>>,
    /// This function may be a stub function back into the Rust runtime. If this is set then this
    /// function has an empty bytecode array and default values for many other fields.
    runtime_function_id: Option<RuntimeFunctionId>,
    /// JIT native-entry cache, packed: low 48 bits are the compiled
    /// body's function-entry target address (0 = none), high 16 bits
    /// the low bits of (code epoch + 1) at install time, biased so a
    /// freshly allocated function (all zero) never looks installed in
    /// epoch 0. Not a GC pointer: the target is executable-arena
    /// memory, and every eviction/GC-repair path bumps the code epoch,
    /// so a stale entry self-invalidates by generation mismatch and is
    /// cleared when next observed. Consumers must still revalidate
    /// through the code cache before executing (the entry is an
    /// admission hint, never a jump target by itself), so generation
    /// wrap or arena address reuse cannot admit wrongly. It lives on
    /// the shared function template rather than each closure: growing
    /// ClosureObject 48->56 bytes measurably regressed closure-heavy
    /// kernels (arrayMap in-suite +30%), and one entry serves every
    /// closure instance of the function.
    native_entry: u64,
    /// JIT feedback vector, packed into one word (see
    /// `FunctionFeedback`): warmup call count, call signature
    /// (argc stability, argument representation classes),
    /// receiver-shape fingerprint, sampled branch outcomes, and
    /// compile history. Recorded only while the JIT is enabled,
    /// on the shared function template so it survives moving GCs
    /// and closure churn with no side table to repair. It is a
    /// hint for admission and plan formation only: no generated
    /// code reads it and no semantics depend on it, so stale or
    /// sampled values can only change when compilation happens.
    feedback: u64,
    /// Inlined bytecode array for the function.
    bytecode: InlineArray<u8>,
}

impl BytecodeFunction {
    pub fn new(
        cx: Context,
        bytecode: Vec<u8>,
        constant_table: Option<Handle<ConstantTable>>,
        exception_handlers: Option<Handle<ExceptionHandlers>>,
        caches: Option<Handle<CacheArray>>,
        realm: Handle<Realm>,
        num_registers: u32,
        num_parameters: u32,
        function_length: u32,
        estimated_num_properties: u8,
        is_strict: bool,
        is_constructor: bool,
        is_class_constructor: bool,
        is_base_constructor: bool,
        is_async: bool,
        is_generator: bool,
        new_target_index: Option<u32>,
        name: Option<Handle<StringValue>>,
        source_file: Handle<SourceFile>,
        source_map: Handle<ByteArray>,
    ) -> AllocResult<Handle<BytecodeFunction>> {
        let size = Self::calculate_size_in_bytes(bytecode.len());
        let mut object = cx.alloc_uninit_with_size::<BytecodeFunction>(size)?;

        let mut flags = BytecodeFunctionFlags::empty();
        flags.set(BytecodeFunctionFlags::IS_STRICT, is_strict);
        flags.set(BytecodeFunctionFlags::IS_CONSTRUCTOR, is_constructor);
        flags.set(BytecodeFunctionFlags::IS_CLASS_CONSTRUCTOR, is_class_constructor);
        flags.set(BytecodeFunctionFlags::IS_BASE_CONSTRUCTOR, is_base_constructor);
        flags.set(BytecodeFunctionFlags::IS_ASYNC, is_async);
        flags.set(BytecodeFunctionFlags::IS_GENERATOR, is_generator);

        object.shape = cx.shapes.get(HeapItemKind::BytecodeFunction);
        object.constant_table = constant_table.map(|c| *c);
        object.exception_handlers = exception_handlers.map(|h| *h);
        object.caches = caches.map(|c| *c);
        object.realm = *realm;
        object.num_registers = num_registers;
        object.num_parameters = num_parameters;
        object.function_length = function_length;
        object.estimated_num_properties = estimated_num_properties;
        object.flags = flags;
        object.new_target_index = new_target_index;
        object.name = name.map(|n| *n);
        object.source_file = Some(*source_file);
        object.source_map = Some(*source_map);
        object.runtime_function_id = None;
        object.native_entry = 0;
        object.feedback = 0;
        object.bytecode.init_from_slice(&bytecode);

        Ok(object.to_handle())
    }

    pub fn new_rust_runtime_function(
        cx: Context,
        runtime_func_id: RuntimeFunctionId,
        realm: Handle<Realm>,
        is_constructor: bool,
        name: Option<Handle<StringValue>>,
        function_length: u32,
    ) -> AllocResult<Handle<BytecodeFunction>> {
        let size = Self::calculate_size_in_bytes(0);
        let mut object = cx.alloc_uninit_with_size::<BytecodeFunction>(size)?;

        let mut num_registers = 0;
        let mut new_target_index = None;

        // Native constructors store the new target in the first register
        if is_constructor {
            num_registers = 1;
            new_target_index = Some(0);
        }

        let mut flags = BytecodeFunctionFlags::IS_STRICT;
        flags.set(BytecodeFunctionFlags::IS_CONSTRUCTOR, is_constructor);
        flags.set(BytecodeFunctionFlags::IS_BASE_CONSTRUCTOR, is_constructor);

        object.shape = cx.shapes.get(HeapItemKind::BytecodeFunction);
        object.constant_table = None;
        object.exception_handlers = None;
        object.caches = None;
        object.realm = *realm;
        object.num_registers = num_registers;
        object.num_parameters = 0;
        object.function_length = function_length;
        object.estimated_num_properties = 0;
        object.flags = flags;
        object.new_target_index = new_target_index;
        object.name = name.map(|n| *n);
        object.source_file = None;
        object.source_map = None;
        object.runtime_function_id = Some(runtime_func_id);
        object.native_entry = 0;
        object.feedback = 0;
        object.bytecode.init_from_slice(&[]);

        Ok(object.to_handle())
    }

    const BYTECODE_BYTE_OFFSET: usize = std::mem::offset_of!(BytecodeFunction, bytecode);

    /// Byte offset of the first bytecode byte from the start of the
    /// heap item. JIT tables key bodies by bytecode base address;
    /// weak-table repair after a moving GC recovers the item start
    /// (where the forwarding pointer lives) by subtracting this.
    pub const BYTECODE_DATA_OFFSET: usize =
        Self::BYTECODE_BYTE_OFFSET + InlineArray::<u8>::data_byte_offset();

    fn calculate_size_in_bytes(bytecode_len: usize) -> usize {
        Self::BYTECODE_BYTE_OFFSET + InlineArray::<u8>::calculate_size_in_bytes(bytecode_len)
    }

    /// The cached JIT function-entry target and its install generation
    /// (low 16 bits of code epoch + 1), or (0, 0) when none is cached.
    #[inline]
    pub fn native_entry(&self) -> (usize, u64) {
        ((self.native_entry & 0xffff_ffff_ffff) as usize, self.native_entry >> 48)
    }

    #[inline]
    pub fn set_native_entry(&mut self, target: usize, generation: u64) {
        debug_assert!(target >> 48 == 0, "native entry target must fit 48 bits");
        self.native_entry =
            (target as u64 & 0xffff_ffff_ffff) | (((generation + 1) & 0xffff) << 48);
    }

    #[inline]
    pub fn clear_native_entry(&mut self) {
        self.native_entry = 0;
    }

    #[inline]
    pub fn feedback(&self) -> FunctionFeedback {
        FunctionFeedback(self.feedback)
    }

    #[inline]
    pub fn set_feedback(&mut self, feedback: FunctionFeedback) {
        self.feedback = feedback.0;
    }

    #[inline]
    pub fn bytecode(&self) -> &[u8] {
        self.bytecode.as_slice()
    }

    #[inline]
    pub fn constant_table_ptr(&self) -> Option<HeapPtr<ConstantTable>> {
        self.constant_table
    }

    #[inline]
    pub fn exception_handlers_ptr(&self) -> Option<HeapPtr<ExceptionHandlers>> {
        self.exception_handlers
    }

    #[inline]
    pub fn caches_ptr(&self) -> Option<HeapPtr<CacheArray>> {
        self.caches
    }

    #[inline]
    pub fn realm_ptr(&self) -> HeapPtr<Realm> {
        self.realm
    }

    #[inline]
    pub fn realm(&self) -> Handle<Realm> {
        self.realm.to_handle()
    }

    #[inline]
    pub fn num_parameters(&self) -> u32 {
        self.num_parameters
    }

    #[inline]
    pub fn function_length(&self) -> u32 {
        self.function_length
    }

    #[inline]
    pub fn is_generated(&self) -> bool {
        !self.flags.contains(BytecodeFunctionFlags::IS_STUB)
    }

    pub fn set_is_stub(&mut self) {
        self.flags.insert(BytecodeFunctionFlags::IS_STUB);
    }

    pub fn is_stub_in_code(&self) -> bool {
        self.flags.contains(BytecodeFunctionFlags::IS_STUB_IN_CODE)
    }

    pub fn set_is_stub_in_code(&mut self) {
        self.flags.insert(BytecodeFunctionFlags::IS_STUB_IN_CODE);
    }

    /// The function that replaces this stub. The table is not needed for anything else.
    pub fn generated_ptr(&self) -> Option<HeapPtr<BytecodeFunction>> {
        debug_assert!(!self.is_generated());
        Some(self.constant_table?.get_constant(0).as_pointer().cast())
    }

    pub fn set_generated(&mut self, table: HeapPtr<ConstantTable>) {
        debug_assert!(!self.is_generated());
        self.constant_table = Some(table);
    }

    /// The ID of this stub, which is the operand of its only instruction.
    pub fn lazy_id(&self) -> u32 {
        debug_assert!(!self.is_generated());
        let (instr, _) = InstructionIterator::new(self.bytecode())
            .next()
            .expect("a stub has an instruction");
        instr.get_raw_operand_unsigned(0) as u32
    }

    #[inline]
    pub fn num_registers(&self) -> u32 {
        self.num_registers
    }

    #[inline]
    pub fn estimated_num_properties(&self) -> u8 {
        self.estimated_num_properties
    }

    #[inline]
    pub fn is_strict(&self) -> bool {
        self.flags.contains(BytecodeFunctionFlags::IS_STRICT)
    }

    #[inline]
    pub fn is_constructor(&self) -> bool {
        self.flags.contains(BytecodeFunctionFlags::IS_CONSTRUCTOR)
    }

    #[inline]
    pub fn is_class_constructor(&self) -> bool {
        self.flags
            .contains(BytecodeFunctionFlags::IS_CLASS_CONSTRUCTOR)
    }

    #[inline]
    pub fn is_base_constructor(&self) -> bool {
        self.flags
            .contains(BytecodeFunctionFlags::IS_BASE_CONSTRUCTOR)
    }

    #[inline]
    pub fn is_async(&self) -> bool {
        self.flags.contains(BytecodeFunctionFlags::IS_ASYNC)
    }

    #[inline]
    pub fn is_generator(&self) -> bool {
        self.flags.contains(BytecodeFunctionFlags::IS_GENERATOR)
    }

    #[inline]
    pub fn new_target_index(&self) -> Option<u32> {
        self.new_target_index
    }

    #[inline]
    pub fn name(&self) -> Option<Handle<StringValue>> {
        self.name.map(|n| n.to_handle())
    }

    #[inline]
    pub fn name_ptr(&self) -> Option<HeapPtr<StringValue>> {
        self.name
    }

    #[inline]
    pub fn source_file_ptr(&self) -> Option<HeapPtr<SourceFile>> {
        self.source_file
    }

    #[inline]
    pub fn source_map_ptr(&self) -> Option<HeapPtr<ByteArray>> {
        self.source_map
    }

    #[inline]
    pub fn source_range(&self) -> Option<Range<Pos>> {
        self.source_map.map(BytecodeSourceMap::get_function_range)
    }

    #[inline]
    pub fn runtime_function_id(&self) -> Option<RuntimeFunctionId> {
        self.runtime_function_id
    }
}

impl HeapPtr<BytecodeFunction> {
    pub fn to_dot_graph(&self) -> DotGraphBuilder {
        bytecode_function_to_dot_graph(*self)
    }
}

impl DebugPrint for HeapPtr<BytecodeFunction> {
    /// Debug print this function only.
    fn debug_format(&self, printer: &mut DebugPrinter) {
        let name = if let Some(name) = self.name {
            name.to_handle().format().unwrap()
        } else {
            "<anonymous>".to_owned()
        };

        // Write the function name and stop if in short mode
        printer.write_heap_item_with_context(self.cast(), &name);

        if printer.is_short_mode() {
            return;
        }

        // Entire body is indented
        printer.write(" {\n");
        printer.inc_indent();

        // Followed by some function metadata
        printer.write_indent();
        printer.write(&format!(
            "Parameters: {}, Registers: {}\n",
            self.num_parameters(),
            self.num_registers()
        ));

        // Followed by instructions which are further indented
        printer.inc_indent();
        debug_format_instructions(*self, printer);
        printer.dec_indent();

        // Followed by the constant table if present
        if let Some(constant_table) = self.constant_table_ptr() {
            printer.write_indent();
            constant_table.debug_format(printer);
        }

        // Followed by the exception handlers if present
        if let Some(exception_handlers) = self.exception_handlers_ptr() {
            printer.write_indent();
            exception_handlers.debug_format(printer);
        }

        printer.dec_indent();
        printer.write_indent();
        printer.write("}\n");
    }
}

pub fn dump_bytecode_function(cx: Context, func: HeapPtr<BytecodeFunction>) {
    let mut printer = DebugPrinter::new(DebugPrintMode::Verbose);
    printer.set_ignore_raw_bytes(/* ignore_raw_bytes */ true);

    func.debug_format(&mut printer);
    let bytecode_string = printer.finish();

    cx.print_or_add_to_dump_buffer(&bytecode_string);
}

/// Packed per-function JIT feedback (survey item 13). Layout:
/// calls [0..20) saturating warmup entries; last argc [20..24)
/// capped at 15; argc-varying [24]; argument representation
/// classes [25..33), two bits for each of the first four
/// arguments (0 unknown, 1 SMI only, 2 number, 3 other/mixed --
/// the conversion feedback: a class that widens past SMI/number
/// predicts guard exits in arithmetic plans and segments);
/// receiver shape fingerprint [33..41) with varying [41] and
/// seen [42]; sampled branch taken [43..49) and not-taken
/// [49..55), both saturating; compiles [55..59) saturating;
/// log2 of the call count at the last compile [59..64), so
/// re-admission after a cache eviction must re-earn its funding
/// instead of recompiling on the next call.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct FunctionFeedback(pub u64);

impl FunctionFeedback {
    pub const REP_UNKNOWN: u64 = 0;
    pub const REP_SMI: u64 = 1;
    pub const REP_NUMBER: u64 = 2;
    pub const REP_OTHER: u64 = 3;

    fn field(self, shift: u32, mask: u64) -> u64 {
        (self.0 >> shift) & mask
    }
    fn with_field(mut self, shift: u32, mask: u64, value: u64) -> Self {
        self.0 = (self.0 & !(mask << shift)) | ((value & mask) << shift);
        self
    }

    pub fn calls(self) -> u32 {
        self.field(0, 0xf_ffff) as u32
    }
    pub fn argc(self) -> u32 {
        self.field(20, 0xf) as u32
    }
    pub fn argc_varying(self) -> bool {
        self.field(24, 1) != 0
    }
    pub fn arg_rep(self, index: usize) -> u64 {
        self.field(25 + 2 * index as u32, 3)
    }
    /// Every sampled argument class is SMI/number (or unsampled).
    pub fn args_numeric(self) -> bool {
        (0..4).all(|i| self.arg_rep(i) != Self::REP_OTHER)
    }
    pub fn receiver_seen(self) -> bool {
        self.field(42, 1) != 0
    }
    pub fn receiver_varying(self) -> bool {
        self.field(41, 1) != 0
    }
    pub fn branch_taken(self) -> u32 {
        self.field(43, 0x3f) as u32
    }
    pub fn branch_not_taken(self) -> u32 {
        self.field(49, 0x3f) as u32
    }
    pub fn compiles(self) -> u32 {
        self.field(55, 0xf) as u32
    }
    pub fn calls_at_compile(self) -> u32 {
        let log = self.field(59, 0x1f) as u32;
        if log == 0 { 0 } else { 1u32 << log.min(20) }
    }
    /// Stable signature worth trusting for earlier admission and
    /// faster plan maturation: enough calls, one argc, numeric
    /// argument classes, one receiver shape (or none seen).
    pub fn signature_stable(self) -> bool {
        self.calls() >= 64
            && !self.argc_varying()
            && self.args_numeric()
            && !self.receiver_varying()
    }

    /// `record_call` without a sample.
    #[inline]
    pub fn count_call(self) -> Self {
        let calls = (self.calls() + 1).min(0xf_ffff);
        self.with_field(0, 0xf_ffff, u64::from(calls))
    }

    /// Record one function entry. The call count advances every
    /// entry; the signature fields update only on sampled entries
    /// (`sample`), so the hot call path pays one saturating
    /// increment plus a predictable branch. `arg_reps` holds the
    /// representation class of each of the first four arguments
    /// and `receiver_shape` the receiver's shape address (0 for a
    /// non-object receiver); both are read only when sampling.
    pub fn record_call(
        mut self,
        sample: bool,
        argc: usize,
        arg_reps: [u64; 4],
        receiver_shape: usize,
        amount: u32,
    ) -> Self {
        let calls = self.calls().saturating_add(amount).min(0xf_ffff);
        self = self.with_field(0, 0xf_ffff, u64::from(calls));
        if !sample {
            return self;
        }
        let argc = (argc.min(15)) as u32;
        if calls > 16 && argc != self.argc() {
            self = self.with_field(24, 1, 1);
        }
        self = self.with_field(20, 0xf, u64::from(argc));
        for (index, rep) in arg_reps.into_iter().enumerate() {
            if index >= argc as usize && argc < 4 {
                break;
            }
            let old = self.arg_rep(index);
            let widened = match (old, rep) {
                (0, rep) => rep,
                (old, rep) if old == rep => old,
                (1, 2) | (2, 1) => 2,
                _ => 3,
            };
            self = self.with_field(25 + 2 * index as u32, 3, widened);
        }
        if receiver_shape != 0 {
            let fingerprint = ((receiver_shape >> 4) ^ (receiver_shape >> 12)) & 0xff;
            if self.receiver_seen() && self.field(33, 0xff) != fingerprint as u64 {
                self = self.with_field(41, 1, 1);
            }
            self = self
                .with_field(33, 0xff, fingerprint as u64)
                .with_field(42, 1, 1);
        }
        self
    }

    pub fn record_branch(mut self, taken: bool) -> Self {
        if taken {
            let count = self.branch_taken().saturating_add(1).min(0x3f);
            self = self.with_field(43, 0x3f, u64::from(count));
        } else {
            let count = self.branch_not_taken().saturating_add(1).min(0x3f);
            self = self.with_field(49, 0x3f, u64::from(count));
        }
        self
    }

    pub fn record_compile(mut self) -> Self {
        let compiles = self.compiles().saturating_add(1).min(0xf);
        let log = 32 - self.calls().max(1).leading_zeros();
        self = self
            .with_field(55, 0xf, u64::from(compiles))
            .with_field(59, 0x1f, u64::from(log));
        self
    }
}

impl HeapItem for BytecodeFunction {
    fn byte_size(bytecode_function: HeapPtr<Self>) -> usize {
        BytecodeFunction::calculate_size_in_bytes(bytecode_function.bytecode.len())
    }

    fn visit_pointers(mut bytecode_function: HeapPtr<Self>, visitor: &mut impl HeapVisitor) {
        visitor.visit_pointer(&mut bytecode_function.shape);

        visitor.visit_pointer_opt(&mut bytecode_function.constant_table);
        visitor.visit_pointer_opt(&mut bytecode_function.exception_handlers);
        visitor.visit_pointer_opt(&mut bytecode_function.caches);
        visitor.visit_pointer(&mut bytecode_function.realm);
        visitor.visit_pointer_opt(&mut bytecode_function.name);
        visitor.visit_pointer_opt(&mut bytecode_function.source_file);
        visitor.visit_pointer_opt(&mut bytecode_function.source_map);
    }
}

#[cfg(test)]
mod feedback_tests {
    use super::FunctionFeedback;

    #[test]
    fn feedback_packing_round_trips() {
        let mut feedback = FunctionFeedback::default();
        for _ in 0..100 {
            feedback = feedback.record_call(true, 2, [1, 2, 0, 0], 0x12340, 1);
        }
        assert_eq!(feedback.calls(), 100);
        assert_eq!(feedback.argc(), 2);
        assert!(!feedback.argc_varying());
        assert_eq!(feedback.arg_rep(0), FunctionFeedback::REP_SMI);
        assert_eq!(feedback.arg_rep(1), FunctionFeedback::REP_NUMBER);
        assert!(feedback.args_numeric());
        assert!(feedback.receiver_seen());
        assert!(!feedback.receiver_varying());
        assert!(feedback.signature_stable());
        // Widening: SMI arg seen as string, argc changes, new shape.
        feedback = feedback.record_call(true, 3, [3, 2, 1, 0], 0x56780, 1);
        assert!(feedback.argc_varying());
        assert_eq!(feedback.arg_rep(0), FunctionFeedback::REP_OTHER);
        assert!(!feedback.args_numeric());
        assert!(feedback.receiver_varying());
        assert!(!feedback.signature_stable());
        for _ in 0..70 {
            feedback = feedback.record_branch(true);
        }
        feedback = feedback.record_branch(false);
        assert_eq!(feedback.branch_taken(), 63);
        assert_eq!(feedback.branch_not_taken(), 1);
        feedback = feedback.record_compile();
        assert_eq!(feedback.compiles(), 1);
        assert_eq!(feedback.calls_at_compile(), 128);
    }
}
