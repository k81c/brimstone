use crate::runtime::intrinsics::bigint_object::BigIntObject;
use crate::runtime::intrinsics::boolean_object::BooleanObject;
use crate::runtime::intrinsics::number_object::NumberObject;
use crate::runtime::intrinsics::raw_json_object::RawJSONObject;
use crate::runtime::string_object::StringObject;
use crate::{
    common::{string::StringWidth, unicode::is_surrogate_code_point, wtf_8::Wtf8String},
    handle_scope, must,
    runtime::{
        Context, EvalResult, Handle, HeapItemKind, HeapPtr, PropertyKey, Value,
        abstract_operations::{
            KeyOrValue, call, call_object, enumerable_own_property_names, get_v,
            length_of_array_like,
        },
        alloc_error::AllocResult,
        error::type_error,
        get,
        object_value::ObjectValue,
        string_value::{FlatString, StringPieces, StringValue},
        to_string,
        type_utilities::{
            format_i128_to_string, format_number_to_string, is_array, is_callable, to_number,
        },
    },
};

pub struct JSONSerializer {
    /// String that we are building
    builder: Wtf8String,

    stack: Vec<Handle<ObjectValue>>,
    replacer_function: Option<Handle<ObjectValue>>,
    property_list: Option<Vec<Handle<PropertyKey>>>,
    indent: u32,
    gap: Wtf8String,
    /// Maximum nesting depth accepted by `JSON.stringify` (M2 hardening).
    max_depth: u32,
}

impl JSONSerializer {
    pub fn new(
        replacer_function: Option<Handle<ObjectValue>>,
        property_list: Option<Vec<Handle<PropertyKey>>>,
        gap: Wtf8String,
        max_depth: u32,
    ) -> Self {
        JSONSerializer {
            builder: Wtf8String::new(),
            stack: vec![],
            replacer_function,
            property_list,
            indent: 0,
            gap,
            max_depth,
        }
    }

    pub fn build(self, mut cx: Context) -> EvalResult<Handle<StringValue>> {
        Ok(cx.alloc_wtf8_string(&self.builder)?.as_string())
    }

    /// SerializeJSONProperty (https://tc39.es/ecma262/#sec-serializejsonproperty)
    ///
    /// Returns whether the property was successfully serialized. False is equivalent to returning
    /// undefined in the spec.
    pub fn serialize_json_property(
        &mut self,
        cx: Context,
        key: Handle<PropertyKey>,
        holder: Handle<ObjectValue>,
    ) -> EvalResult<bool> {
        // Stop before recursing into another container: deeply nested input must not exhaust the
        // Rust stack. The error is a catchable RangeError, not an uncatchable Terminated.
        if self.stack.len() as u32 >= self.max_depth {
            let error = crate::runtime::error::range_error_value(
                cx,
                "JSON.stringify nesting exceeds the configured depth limit",
            )?;
            return crate::eval_err!(error);
        }

        let mut value = get(cx, holder, key)?;

        // Call toJSON method if one is present
        if value.is_object() || value.is_bigint() {
            let to_json = get_v(cx, value, cx.names.to_json())?;
            if is_callable(to_json) {
                let key_value = key.to_value(cx)?;
                value = call(cx, to_json, value, &[key_value])?;
            }
        }

        // Call replacer function if one was provided
        if let Some(replacer_function) = self.replacer_function {
            let key_value = key.to_value(cx)?;
            value = call_object(cx, replacer_function, holder.into(), &[key_value, value])?;
        }

        // Convert primitive wrapper objects to their underlying primitive value
        if let Some(raw_json_object) = value.as_opt::<RawJSONObject>() {
            // Raw JSON objects have the stored `rawJSON` property used as-is. Object is frozen
            // so we know that the `rawJSON` property will be a string, but assert it anyways
            // for safety.
            let raw_json = must!(get(cx, raw_json_object.as_object(), cx.names.raw_json()));

            assert!(raw_json.is_string());
            let raw_string = raw_json.as_string();

            self.builder.push_wtf8_str(&raw_string.to_wtf8_string()?);

            // We know the exact raw JSON for this entire subtree, so immediately return it
            return Ok(true);
        } else if value.is::<NumberObject>() {
            value = to_number(cx, value)?;
        } else if value.is::<StringObject>() {
            value = to_string(cx, value)?.into();
        } else if let Some(boolean_object) = value.as_opt::<BooleanObject>() {
            value = cx.bool(boolean_object.boolean_data());
        } else if let Some(bigint_object) = value.as_opt::<BigIntObject>() {
            value = bigint_object.bigint_data().into()
        }

        if value.is_null() {
            self.builder.push_str("null");
        } else if value.is_bool() {
            if value.as_bool() {
                self.builder.push_str("true");
            } else {
                self.builder.push_str("false");
            }
        } else if value.is_string() {
            self.serialize_json_string(value.as_string())?;
        } else if value.is_number() {
            let number = value.as_number();
            if number.is_finite() {
                // Inlined ToString on number, formatted into scratch buffers
                let mut int_buf = [0u8; 32];
                let mut ryu_buf = ryu_js::Buffer::new();
                self.builder
                    .push_str(format_number_to_string(number, &mut int_buf, &mut ryu_buf));
            } else {
                self.builder.push_str("null");
            }
        } else if value.is_bigint() {
            return type_error(cx, "BigInt value cannot be serialized to JSON");
        } else if value.is_object() && !is_callable(value) {
            if is_array(cx, value)? {
                self.serialize_json_array(cx, value.as_object())?;
            } else {
                self.serialize_json_object(cx, value.as_object())?;
            }
        } else {
            return Ok(false);
        }

        Ok(true)
    }

    /// QuoteJSONString (https://tc39.es/ecma262/#sec-quotejsonstring)
    fn serialize_json_string(&mut self, string: Handle<StringValue>) -> AllocResult<()> {
        if !write_json_string(&mut self.builder, *string) {
            // Extremely deep concat tree: fall back to the allocating code point iterator.
            // The fast writer has already truncated its partial output.
            self.builder.push_char('"');

            for code_point in string.iter_code_points()? {
                write_json_code_point(&mut self.builder, code_point);
            }

            self.builder.push_char('"');
        }

        Ok(())
    }

    fn indent(&mut self) {
        for _ in 0..self.indent {
            self.builder.push_wtf8_str(&self.gap);
        }
    }

    fn check_for_cycle(&mut self, cx: Context, value: Handle<ObjectValue>) -> EvalResult<()> {
        let value_ptr = *value;
        let has_cycle = self
            .stack
            .iter()
            .any(|ancestor| ancestor.ptr_eq(&value_ptr));

        if has_cycle {
            type_error(cx, "cyclic object cannot be serialized to JSON")
        } else {
            Ok(())
        }
    }

    /// SerializeJSONObject (https://tc39.es/ecma262/#sec-serializejsonobject)
    fn serialize_json_object(
        &mut self,
        cx: Context,
        object: Handle<ObjectValue>,
    ) -> EvalResult<()> {
        self.check_for_cycle(cx, object)?;

        let mut keys = vec![];
        if let Some(property_list) = &self.property_list {
            keys.extend_from_slice(property_list);
        } else {
            let property_key_values = enumerable_own_property_names(cx, object, KeyOrValue::Key)?;
            for property_key_value in property_key_values {
                let property_key = PropertyKey::from_value(cx, property_key_value)?;
                keys.push(property_key.to_handle(cx));
            }
        };

        self.builder.push_char('{');

        self.stack.push(object);
        self.indent += 1;

        let mut has_property = false;

        for key in keys {
            handle_scope!(cx, {
                let string_key = key.to_value(cx)?;
                debug_assert!(string_key.is_string());

                // Mark the string position to revert to if this property should not be added
                let undo_length = self.builder.len();

                // Insert a comma and indentations before all properties but the first
                if has_property {
                    if self.gap.is_empty() {
                        self.builder.push_char(',');
                    } else {
                        self.builder.push_str(",\n");
                        self.indent();
                    }
                } else if !self.gap.is_empty() {
                    // There may be a newline before the first property
                    self.builder.push_char('\n');
                    self.indent();
                }

                // Serialize the key and value separated by a colon
                self.serialize_json_string(string_key.as_string())?;

                self.builder.push_char(':');
                if !self.gap.is_empty() {
                    self.builder.push_char(' ');
                }

                if self.serialize_json_property(cx, key, object)? {
                    has_property = true;
                } else {
                    // If we cannot serialize property, undo back to before this property was added
                    self.builder.truncate(undo_length);
                }
                Ok(()) as EvalResult<()>
            })?;
        }

        self.indent -= 1;
        self.stack.pop();

        // There may be a newline after the last property
        if has_property && !self.gap.is_empty() {
            self.builder.push_char('\n');
            self.indent();
        }

        self.builder.push_char('}');

        Ok(())
    }

    /// SerializeJSONArray (https://tc39.es/ecma262/#sec-serializejsonarray)
    fn serialize_json_array(&mut self, cx: Context, array: Handle<ObjectValue>) -> EvalResult<()> {
        self.check_for_cycle(cx, array)?;

        self.builder.push_char('[');

        self.stack.push(array);
        self.indent += 1;

        // Share key between iterations
        let mut key = PropertyKey::uninit().to_handle(cx);

        let length = length_of_array_like(cx, array)?;
        for i in 0..length {
            handle_scope!(cx, {
                key.replace(PropertyKey::from_u64(cx, i)?);

                // Insert a comma and indentations before all elements but the first
                if i != 0 {
                    if self.gap.is_empty() {
                        self.builder.push_char(',');
                    } else {
                        self.builder.push_str(",\n");
                        self.indent();
                    }
                } else if !self.gap.is_empty() {
                    // There may be a newline before the first element
                    self.builder.push_char('\n');
                    self.indent();
                }

                // Serialize each element, replacing with null if it cannot be serialized
                if !self.serialize_json_property(cx, key, array)? {
                    self.builder.push_str("null");
                }
                Ok(()) as EvalResult<()>
            })?;
        }

        self.indent -= 1;
        self.stack.pop();

        // There may be a newline after the last element
        if length != 0 && !self.gap.is_empty() {
            self.builder.push_char('\n');
            self.indent();
        }

        self.builder.push_char(']');

        Ok(())
    }
}

// ---- Side-effect-free fast path ----
//
// `try_fast_stringify` serializes values whose entire reachable graph is made of plain data:
// ordinary objects and dense arrays with only data properties, primitives, and strings. It is
// a single iterative pass with an explicit frame stack (no Rust recursion), writes directly
// into the output builder, and performs no JS heap allocation and runs no user code, so raw
// heap pointers stay valid for the whole walk and nothing observable can change underneath it.
//
// Anything that could involve a side effect or exotic semantics bails out (returns None) and
// the caller re-runs the generic serializer from scratch: toJSON anywhere on a prototype
// chain, enumerable accessors, proxies and other exotic objects (Date, wrappers, Map, ...),
// sparse arrays, BigInt (generic throws, after any earlier side effects), cycles (generic
// throws), holes whose prototype chain has index properties, and nesting beyond the generic
// depth limit. Because the fast pass itself has no side effects, bailing at any point and
// redoing the work generically preserves exact getter/toJSON order and call counts.
//
// This mirrors the shape of V8's JSON.stringify fast path (iterative, side-effect-free,
// bail-to-generic), adapted to Brimstone's shapes: named-property structure is validated once
// per shape (cached for the duration of the call; shapes cannot change while no user code
// runs), and prototype-chain toJSON / index-property checks are cached per prototype.

/// Maximum container nesting handled by the fast path. Deeper inputs bail to the generic
/// serializer, which enforces the configured depth limit.
const MAX_FAST_DEPTH: usize = 4096;

/// Maximum number of concat-string segments expanded by the fast string writer.
const MAX_CONCAT_SEGMENTS: usize = 1024;

/// Try to serialize `value` with no replacer and no gap. Returns None to bail to the generic
/// serializer, Some(None) if the result is undefined, and Some(Some(builder)) on success.
pub fn try_fast_stringify(
    cx: Context,
    value: Handle<Value>,
    max_depth: u32,
) -> Option<Option<Wtf8String>> {
    if max_depth == 0 {
        return None;
    }

    let mut serializer = FastSerializer::new(cx, max_depth);
    match serializer.write_value(*value) {
        Ok(WriteOutcome::Omitted) => Some(None),
        Ok(WriteOutcome::Written) => {
            if serializer.run() {
                Some(Some(serializer.builder))
            } else {
                None
            }
        }
        Err(Bail) => None,
    }
}

struct Bail;

#[derive(PartialEq)]
enum WriteOutcome {
    Written,
    /// undefined / function / symbol: omitted from objects, null in arrays, undefined at top.
    Omitted,
}

#[derive(Clone, Copy, PartialEq)]
enum FrameKind {
    Object,
    Array,
}

struct Frame {
    object: HeapPtr<ObjectValue>,
    kind: FrameKind,
    /// Next dense index to emit (array elements, or an ordinary object's index properties,
    /// which precede named properties in own-key order).
    next_index: u32,
    /// Dense array-properties length.
    index_len: u32,
    /// Next named property definition to consider (objects only).
    next_named: usize,
    emitted_any: bool,
}

struct FastSerializer {
    builder: Wtf8String,
    max_depth: u32,
    to_json_key: Handle<PropertyKey>,
    frames: Vec<Frame>,
    /// Shape pointer -> named properties are fast-serializable.
    shape_cache: [(usize, bool); 8],
    /// Prototype pointer -> whole chain has no own toJSON.
    proto_to_json_cache: [(usize, bool); 4],
    /// Prototype pointer -> whole chain has no index properties.
    proto_index_cache: [(usize, bool); 4],
    cache_insert: usize,
}

impl FastSerializer {
    fn new(cx: Context, max_depth: u32) -> Self {
        FastSerializer {
            builder: Wtf8String::with_capacity(128),
            max_depth,
            to_json_key: cx.names.to_json(),
            frames: Vec::new(),
            shape_cache: [(0, false); 8],
            proto_to_json_cache: [(0, false); 4],
            proto_index_cache: [(0, false); 4],
            cache_insert: 0,
        }
    }

    fn cache_lookup<const N: usize>(cache: &[(usize, bool); N], key: usize) -> Option<bool> {
        cache.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }

    fn cache_store<const N: usize>(
        &mut self,
        cache: &mut [(usize, bool); N],
        key: usize,
        value: bool,
    ) {
        let slot = self.cache_insert % N;
        self.cache_insert += 1;
        cache[slot] = (key, value);
    }

    /// Process container frames until all are closed. Returns false to bail.
    fn run(&mut self) -> bool {
        while !self.frames.is_empty() {
            match self.step() {
                Ok(()) => {}
                Err(Bail) => return false,
            }
        }
        true
    }

    /// Emit the next child of the innermost container, or close it if exhausted.
    fn step(&mut self) -> Result<(), Bail> {
        let frame = self.frames.last_mut().unwrap();
        let object = frame.object;
        let kind = frame.kind;

        if frame.next_index < frame.index_len {
            let index = frame.next_index;
            frame.next_index += 1;

            let dense = object
                .array_properties()
                .as_dense_opt()
                .expect("validated dense");
            let value = dense.get_unchecked(index);

            if value.is_empty() {
                // Hole. In an array it serializes as null unless an index property is
                // inherited; in an ordinary object the key is simply absent unless inherited.
                // Either way an inherited index property would be read (possibly via a
                // getter), so require an index-free prototype chain.
                if !self.proto_chain_index_free(object.prototype()) {
                    return Err(Bail);
                }
                if kind == FrameKind::Array {
                    if index != 0 {
                        self.builder.push_byte_unchecked(b',');
                    }
                    self.builder.push_str("null");
                }
                return Ok(());
            }

            self.check_child_depth()?;

            let undo_length = self.builder.len();
            if kind == FrameKind::Array {
                if index != 0 {
                    self.builder.push_byte_unchecked(b',');
                }
            } else {
                if self.frames.last().unwrap().emitted_any {
                    self.builder.push_byte_unchecked(b',');
                }
                self.builder.push_byte_unchecked(b'"');
                let mut int_buf = [0u8; 32];
                self.builder
                    .push_str(format_i128_to_string(index as i128, &mut int_buf));
                self.builder.push_str("\":");
            }

            // write_value may push a child frame; emitted_any belongs to this frame.
            let frame_index = self.frames.len() - 1;
            match self.write_value(value)? {
                WriteOutcome::Written => {
                    self.frames[frame_index].emitted_any = true;
                }
                WriteOutcome::Omitted => {
                    if kind == FrameKind::Array {
                        self.builder.push_str("null");
                    } else {
                        self.builder.truncate(undo_length);
                    }
                }
            }
            return Ok(());
        }

        if kind == FrameKind::Object {
            let shape = object.shape_ptr();
            let defs_len = shape.property_definitions_slice().len();
            while self.frames.last().unwrap().next_named < defs_len {
                let named_index = self.frames.last().unwrap().next_named;
                self.frames.last_mut().unwrap().next_named += 1;

                // Copy out what we need; the builder borrow must not overlap the shape slice.
                let (key, location, attributes) = {
                    let def = &shape.property_definitions_slice()[named_index];
                    (def.key, def.location, def.attributes)
                };

                if !attributes.is_enumerable() || attributes.is_private() || key.is_symbol() {
                    continue;
                }

                self.check_child_depth()?;

                let value = object.lookup_location_unchecked(location);
                let undo_length = self.builder.len();
                if self.frames.last().unwrap().emitted_any {
                    self.builder.push_byte_unchecked(b',');
                }
                if !write_json_string(&mut self.builder, key.as_string()) {
                    return Err(Bail);
                }
                self.builder.push_byte_unchecked(b':');

                let frame_index = self.frames.len() - 1;
                match self.write_value(value)? {
                    WriteOutcome::Written => {
                        self.frames[frame_index].emitted_any = true;
                    }
                    WriteOutcome::Omitted => {
                        self.builder.truncate(undo_length);
                    }
                }
                return Ok(());
            }
        }

        // Container exhausted: close it.
        self.builder.push_byte_unchecked(match kind {
            FrameKind::Object => b'}',
            FrameKind::Array => b']',
        });
        self.frames.pop();
        Ok(())
    }

    /// The generic serializer checks the depth limit before serializing each child property,
    /// so bail (letting it produce the exact RangeError) at the same point.
    fn check_child_depth(&self) -> Result<(), Bail> {
        if self.frames.len() >= self.max_depth as usize {
            Err(Bail)
        } else {
            Ok(())
        }
    }

    fn write_value(&mut self, value: Value) -> Result<WriteOutcome, Bail> {
        if value.is_null() {
            self.builder.push_str("null");
        } else if value.is_bool() {
            self.builder
                .push_str(if value.as_bool() { "true" } else { "false" });
        } else if value.is_number() {
            let number = value.as_number();
            if number.is_finite() {
                let mut int_buf = [0u8; 32];
                let mut ryu_buf = ryu_js::Buffer::new();
                self.builder
                    .push_str(format_number_to_string(number, &mut int_buf, &mut ryu_buf));
            } else {
                self.builder.push_str("null");
            }
        } else if value.is_string() {
            if !write_json_string(&mut self.builder, value.as_string()) {
                return Err(Bail);
            }
        } else if value.is_undefined() || value.is_symbol() {
            return Ok(WriteOutcome::Omitted);
        } else if value.is_bigint() {
            // Generic path checks BigInt.prototype.toJSON and otherwise throws TypeError.
            return Err(Bail);
        } else if value.is_object() {
            let object = value.as_object();
            match object.shape_ptr().kind() {
                HeapItemKind::OrdinaryObject | HeapItemKind::ArrayObject => {
                    self.push_container(object)?;
                }
                HeapItemKind::ClosureObject => {
                    // Callable: omitted, but only after the generic toJSON lookup, so verify
                    // there is no toJSON on the function or its prototype chain.
                    if object.has_named_property(self.to_json_key)
                        || !self.proto_chain_no_to_json(object.prototype())
                    {
                        return Err(Bail);
                    }
                    return Ok(WriteOutcome::Omitted);
                }
                // Proxies, wrappers, Date, Map, typed arrays, raw JSON, ...: generic path.
                _ => return Err(Bail),
            }
        } else {
            return Err(Bail);
        }

        Ok(WriteOutcome::Written)
    }

    fn push_container(&mut self, object: HeapPtr<ObjectValue>) -> Result<(), Bail> {
        if self.frames.len() >= MAX_FAST_DEPTH {
            return Err(Bail);
        }
        // Cycle: bail so the generic serializer throws the TypeError in spec order.
        if self.frames.iter().any(|frame| frame.object.ptr_eq(&object)) {
            return Err(Bail);
        }

        let shape = object.shape_ptr();
        let kind = match shape.kind() {
            HeapItemKind::OrdinaryObject => FrameKind::Object,
            HeapItemKind::ArrayObject => FrameKind::Array,
            _ => return Err(Bail),
        };

        // Map-mode objects have no shape property definitions to iterate.
        if shape.is_map_mode() {
            return Err(Bail);
        }
        if !self.shape_named_properties_fast(shape) {
            return Err(Bail);
        }
        if !self.proto_chain_no_to_json(object.prototype()) {
            return Err(Bail);
        }
        // Sparse index properties may be accessors / non-enumerable; dense ones are always
        // plain enumerable data properties (or holes).
        let Some(dense) = object.array_properties().as_dense_opt() else {
            return Err(Bail);
        };

        self.builder.push_byte_unchecked(match kind {
            FrameKind::Object => b'{',
            FrameKind::Array => b'[',
        });
        self.frames.push(Frame {
            object,
            kind,
            next_index: 0,
            index_len: dense.len(),
            next_named: 0,
            emitted_any: false,
        });
        Ok(())
    }

    /// Whether a shape's named properties can be read directly: no own toJSON (it would be
    /// called, whatever its attributes), no enumerable accessors (getters would run), and no
    /// array-index keys in named storage (defensive; index keys live in array properties).
    /// Non-enumerable accessors other than toJSON are never read by JSON.stringify.
    fn shape_named_properties_fast(
        &mut self,
        shape: HeapPtr<crate::runtime::shape::Shape>,
    ) -> bool {
        let key = shape.as_ptr() as usize;
        if let Some(cached) = Self::cache_lookup(&self.shape_cache, key) {
            return cached;
        }

        let to_json_key = *self.to_json_key;
        let fast = shape.property_definitions_slice().iter().all(|def| {
            def.key != to_json_key
                && !def.key.is_array_index()
                && !(def.attributes.is_accessor() && def.attributes.is_enumerable())
        });

        let mut cache = self.shape_cache;
        self.cache_store(&mut cache, key, fast);
        self.shape_cache = cache;
        fast
    }

    /// Whether no object on the prototype chain has an own toJSON property. Only plain
    /// prototype kinds are inspected; anything exotic (proxy, global object, module
    /// namespace, wrapper, ...) bails, since its own-property lookup may not be plain
    /// named-property storage.
    fn proto_chain_no_to_json(&mut self, proto: Option<HeapPtr<ObjectValue>>) -> bool {
        let Some(proto) = proto else {
            return true;
        };
        let key = proto.as_ptr() as usize;
        if let Some(cached) = Self::cache_lookup(&self.proto_to_json_cache, key) {
            return cached;
        }

        let mut current = Some(proto);
        let mut depth = 0;
        let result = loop {
            let Some(object) = current else {
                break true;
            };
            depth += 1;
            if depth > 128 {
                break false;
            }
            match object.shape_ptr().kind() {
                HeapItemKind::OrdinaryObject
                | HeapItemKind::ObjectPrototypeObject
                | HeapItemKind::ArrayObject
                | HeapItemKind::ClosureObject => {}
                _ => break false,
            }
            if object.has_named_property(self.to_json_key) {
                break false;
            }
            current = object.prototype();
        };

        let mut cache = self.proto_to_json_cache;
        self.cache_store(&mut cache, key, result);
        self.proto_to_json_cache = cache;
        result
    }

    /// Whether no object on the prototype chain has any index property, so holes read as
    /// absent. Same conservative prototype-kind whitelist as the toJSON check (this also
    /// excludes string/typed-array/arguments prototypes with virtual index properties).
    fn proto_chain_index_free(&mut self, proto: Option<HeapPtr<ObjectValue>>) -> bool {
        let Some(proto) = proto else {
            return true;
        };
        let key = proto.as_ptr() as usize;
        if let Some(cached) = Self::cache_lookup(&self.proto_index_cache, key) {
            return cached;
        }

        let mut current = Some(proto);
        let mut depth = 0;
        let result = loop {
            let Some(object) = current else {
                break true;
            };
            depth += 1;
            if depth > 128 {
                break false;
            }
            match object.shape_ptr().kind() {
                HeapItemKind::OrdinaryObject
                | HeapItemKind::ObjectPrototypeObject
                | HeapItemKind::ArrayObject
                | HeapItemKind::ClosureObject => {}
                _ => break false,
            }
            if object.array_properties().has_index_properties() {
                break false;
            }
            current = object.prototype();
        };

        let mut cache = self.proto_index_cache;
        self.cache_store(&mut cache, key, result);
        self.proto_index_cache = cache;
        result
    }
}

/// Write a quoted, escaped JSON string (QuoteJSONString) without allocating. Handles flat and
/// concat (rope) strings by walking segments; a surrogate pair split across segments is
/// combined, and lone surrogates are escaped. Returns false only if the concat tree is
/// absurdly deep, in which case the builder is restored to its entry length.
fn write_json_string(builder: &mut Wtf8String, string: HeapPtr<StringValue>) -> bool {
    let start_length = builder.len();
    builder.push_byte_unchecked(b'"');

    let mut pending_high_surrogate: Option<u16> = None;

    // Piecewise over flat/concat/sliced representations; no
    // flattening, and a surrogate pair split across pieces is
    // combined via the pending high surrogate.
    let mut segments = 0usize;
    for (flat, start, len) in StringPieces::new(string) {
        segments += 1;
        if segments > MAX_CONCAT_SEGMENTS {
            builder.truncate(start_length);
            return false;
        }
        write_flat_json_string_segment_range(
            builder,
            flat,
            start as usize,
            len as usize,
            &mut pending_high_surrogate,
        );
    }

    if let Some(high) = pending_high_surrogate {
        write_unicode_escape(builder, high);
    }
    builder.push_byte_unchecked(b'"');
    true
}

fn write_flat_json_string_segment_range(
    builder: &mut Wtf8String,
    flat: HeapPtr<FlatString>,
    start: usize,
    len: usize,
    pending_high_surrogate: &mut Option<u16>,
) {
    match flat.width() {
        StringWidth::OneByte => {
            // A pending high surrogate cannot pair with a Latin-1 code unit.
            if let Some(high) = pending_high_surrogate.take() {
                write_unicode_escape(builder, high);
            }
            write_one_byte_json_segment(builder, &flat.as_one_byte_slice()[start..start + len]);
        }
        StringWidth::TwoByte => {
            write_two_byte_json_segment(
                builder,
                &flat.as_two_byte_slice()[start..start + len],
                pending_high_surrogate,
            );
        }
    }
}

/// SWAR mask with the high bit set in each byte lane that may need escaping: control
/// characters, quote, backslash, and non-ASCII. Borrow propagation between lanes can set
/// extra bits (false positives), which the scalar loop rechecks; there are no false
/// negatives for the byte classes tested.
#[inline]
fn swar_escape_mask(word: u64) -> u64 {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGHS: u64 = 0x8080_8080_8080_8080;

    let has_zero_byte = |x: u64| x.wrapping_sub(ONES) & !x & HIGHS;
    let quote = has_zero_byte(word ^ (ONES * b'"' as u64));
    let backslash = has_zero_byte(word ^ (ONES * b'\\' as u64));
    // Bytes below 0x20.
    let control = word.wrapping_sub(ONES * 0x20) & !word & HIGHS;
    let non_ascii = word & HIGHS;

    quote | backslash | control | non_ascii
}

#[inline]
fn is_plain_ascii_byte(byte: u8) -> bool {
    (0x20..0x80).contains(&byte) && byte != b'"' && byte != b'\\'
}

fn write_one_byte_json_segment(builder: &mut Wtf8String, bytes: &[u8]) {
    let mut i = 0;
    let mut run_start = 0;

    while i < bytes.len() {
        if bytes.len() - i >= 8 {
            let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
            let mask = swar_escape_mask(word);
            if mask == 0 {
                i += 8;
                continue;
            }
            i += (mask.trailing_zeros() / 8) as usize;
        }

        let byte = bytes[i];
        if is_plain_ascii_byte(byte) {
            // SWAR false positive; the run continues.
            i += 1;
            continue;
        }

        builder.push_bytes_unchecked(&bytes[run_start..i]);
        write_json_escape_byte(builder, byte);
        i += 1;
        run_start = i;
    }

    builder.push_bytes_unchecked(&bytes[run_start..]);
}

/// Escape or encode a single one-byte (Latin-1) code unit that is not plain ASCII.
fn write_json_escape_byte(builder: &mut Wtf8String, byte: u8) {
    match byte {
        b'"' => builder.push_str("\\\""),
        b'\\' => builder.push_str("\\\\"),
        0x08 => builder.push_str("\\b"),
        0x0C => builder.push_str("\\f"),
        b'\n' => builder.push_str("\\n"),
        b'\r' => builder.push_str("\\r"),
        b'\t' => builder.push_str("\\t"),
        0x00..=0x1F => write_unicode_escape(builder, byte as u16),
        // Latin-1 supplement: two-byte UTF-8 encoding.
        _ => {
            builder.push_byte_unchecked(0xC0 | (byte >> 6));
            builder.push_byte_unchecked(0x80 | (byte & 0x3F));
        }
    }
}

fn write_two_byte_json_segment(
    builder: &mut Wtf8String,
    units: &[u16],
    pending_high_surrogate: &mut Option<u16>,
) {
    let mut i = 0;
    while i < units.len() {
        let unit = units[i];

        if let Some(high) = pending_high_surrogate.take() {
            if (0xDC00..0xE000).contains(&unit) {
                let code_point =
                    0x10000 + (((high as u32) & 0x3FF) << 10) + ((unit as u32) & 0x3FF);
                builder.push(code_point);
                i += 1;
                continue;
            }
            write_unicode_escape(builder, high);
            // Fall through to process this unit normally.
        }

        if unit < 0x80 && is_plain_ascii_byte(unit as u8) {
            // Copy the ASCII run, narrowing code units to bytes in stack chunks.
            let mut chunk = [0u8; 64];
            let mut chunk_len = 0;
            while i < units.len() {
                let unit = units[i];
                if unit >= 0x80 || !is_plain_ascii_byte(unit as u8) {
                    break;
                }
                chunk[chunk_len] = unit as u8;
                chunk_len += 1;
                i += 1;
                if chunk_len == chunk.len() {
                    builder.push_bytes_unchecked(&chunk);
                    chunk_len = 0;
                }
            }
            builder.push_bytes_unchecked(&chunk[..chunk_len]);
            continue;
        }

        i += 1;
        match unit {
            0x22 => builder.push_str("\\\""),
            0x5C => builder.push_str("\\\\"),
            0x08 => builder.push_str("\\b"),
            0x0C => builder.push_str("\\f"),
            0x0A => builder.push_str("\\n"),
            0x0D => builder.push_str("\\r"),
            0x09 => builder.push_str("\\t"),
            0xD800..0xDC00 => *pending_high_surrogate = Some(unit),
            0xDC00..0xE000 => write_unicode_escape(builder, unit),
            0x00..=0x1F => write_unicode_escape(builder, unit),
            _ => builder.push(unit as u32),
        }
    }
}

fn write_unicode_escape(builder: &mut Wtf8String, code_unit: u16) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    builder.push_str("\\u");
    builder.push_byte_unchecked(HEX[(code_unit >> 12) as usize & 0xF]);
    builder.push_byte_unchecked(HEX[(code_unit >> 8) as usize & 0xF]);
    builder.push_byte_unchecked(HEX[(code_unit >> 4) as usize & 0xF]);
    builder.push_byte_unchecked(HEX[code_unit as usize & 0xF]);
}

/// Escape or encode a single code point, for the generic serializer's fallback path.
fn write_json_code_point(builder: &mut Wtf8String, code_point: u32) {
    match code_point {
        0x08 => builder.push_str("\\b"),
        0x0C => builder.push_str("\\f"),
        0x09 => builder.push_str("\\t"),
        0x0A => builder.push_str("\\n"),
        0x0D => builder.push_str("\\r"),
        0x22 => builder.push_str("\\\""),
        0x5C => builder.push_str("\\\\"),
        _ if code_point < 0x20 || is_surrogate_code_point(code_point) => {
            write_unicode_escape(builder, code_point as u16)
        }
        _ => builder.push(code_point),
    }
}
