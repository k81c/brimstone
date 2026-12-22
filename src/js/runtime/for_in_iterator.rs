use std::collections::HashSet;

use crate::runtime::{
    Context, EvalResult, Handle, HeapItemKind, HeapPtr, PropertyKey, Value,
    alloc_error::AllocResult,
    collections::{InlineArray, VecInstance, vec::ValueVec},
    gc::{HeapItem, HeapVisitor},
    object_value::ObjectValue,
    shape::Shape,
    string_value::StringValue,
};

/// One entry of the shape-keyed for-in enumeration cache (stored in
/// `ContextCell::for_in_enum_cache`, visited as a GC root).
///
/// The cached data is the *named* (non-index) enumerable string keys of
/// every level of the prototype chain, already shadow-filtered against
/// the named keys of earlier levels, plus the prototype level objects.
/// Indexed keys are deliberately not cached: they are per-object (not
/// per-shape) and are scanned lazily from the live array properties at
/// each level, which also makes indexed addition/deletion during
/// iteration behave like the spec's per-level walk.
///
/// Validity: the entry is keyed by the receiver's shape identity, which
/// fixes the receiver's named property definitions and (for a
/// non-prototype receiver) its prototype object. Mutations of the
/// prototype chain's named properties are caught by the B3 validity
/// epochs: at fill time the chain is registered for guard invalidation
/// (`request_*_validity_guard`), so any named define/delete/
/// setPrototypeOf/preventExtensions/map-mode conversion on a prototype
/// (or an ancestor) bumps the immediate prototype shape's epoch, and
/// likewise the receiver's own epoch when the receiver itself is a
/// prototype object. Indexed mutations do not bump epochs, but they
/// cannot affect the cached named list (index and named keys are
/// disjoint) and are observed live by the lazy indexed scan.
pub struct ForInEnumCacheEntry {
    shape: HeapPtr<Shape>,
    receiver_epoch: u32,
    proto_epoch: u32,
    has_proto: bool,
    data: HeapPtr<ValueVec>,
}

impl ForInEnumCacheEntry {
    pub fn visit_roots(&mut self, visitor: &mut impl HeapVisitor) {
        visitor.visit_pointer(&mut self.shape);
        visitor.visit_pointer(&mut self.data);
    }
}

/// Maximum number of cached enumeration shapes. Entries are kept in
/// insertion order and evicted oldest-first; lookup scans from the
/// newest end so hot shapes inserted recently hit first.
const FOR_IN_ENUM_CACHE_CAPACITY: usize = 64;

/// Object kinds whose [[OwnPropertyKeys]] is exactly the ordinary one
/// (indexed keys, then named string/symbol keys from the shape), plus
/// ArrayObject whose only extra key is the non-enumerable `length`.
/// Everything else (proxy, function, string/typed-array/arguments/
/// global/module-namespace exotics, ...) takes the legacy path.
fn kind_is_enumerable_fast(kind: HeapItemKind) -> bool {
    matches!(
        kind,
        HeapItemKind::OrdinaryObject
            | HeapItemKind::ArrayObject
            | HeapItemKind::ObjectPrototypeObject
            | HeapItemKind::ErrorObject
            | HeapItemKind::RegExpObject
            | HeapItemKind::DateObject
            | HeapItemKind::BooleanObject
            | HeapItemKind::NumberObject
            | HeapItemKind::SymbolObject
            | HeapItemKind::BigIntObject
            | HeapItemKind::MapObject
            | HeapItemKind::SetObject
            | HeapItemKind::WeakMapObject
            | HeapItemKind::WeakSetObject
            | HeapItemKind::WeakRefObject
            | HeapItemKind::PromiseObject
            | HeapItemKind::ArrayBufferObject
            | HeapItemKind::DataViewObject
            | HeapItemKind::FinalizationRegistryObject
            | HeapItemKind::RawJSONObject
    )
}

/// An iterator over the keys of an object, used in for-in loops.
///
/// Fast path (see `ForInEnumCacheEntry`): named keys come from the
/// shape-keyed enumeration cache shared by all objects with the same
/// shape; indexed keys are generated lazily per prototype level from
/// the live array properties. While the receiver shape and the B3
/// epochs still match the values captured at creation, no named key
/// can have been deleted or made non-enumerable, so `next` yields
/// cached keys without a `has_property` check (the deletion fast
/// path). If a mutation is detected, the remaining cached keys fall
/// back to the legacy per-key `has_property` check.
///
/// Legacy path (proxy/map-mode/exotic anywhere in the chain): all keys
/// are calculated up front into the inline `keys` array and each is
/// checked for deletion in `next`, as before.
///
/// Follows the guidance of EnumerateObjectProperties (https://tc39.es/ecma262/#sec-enumerate-object-properties)
/// and For-In Iterator Objects (https://tc39.es/ecma262/#sec-for-in-iterator-objects)
#[repr(C)]
pub struct ForInIterator {
    shape: HeapPtr<Shape>,
    /// The target object that is being iterated over.
    object: HeapPtr<ObjectValue>,
    /// Legacy path: next index in the keys array. Fast path: unused.
    index: usize,
    /// Fast path: shared enumeration data (see layout in
    /// `build_enum_data`). None on the legacy path.
    enum_data: Option<HeapPtr<ValueVec>>,
    /// Fast path: receiver shape captured at creation, for the
    /// deletion fast-path validation.
    receiver_shape: Option<HeapPtr<Shape>>,
    receiver_epoch: u32,
    proto_epoch: u32,
    has_proto: bool,
    /// Fast path state: current prototype level, phase within the
    /// level (0 = indexed keys, 1 = named keys), indexed cursor
    /// (next index to consider), named cursor (absolute offset into
    /// enum_data), and whether a mutation invalidated the fast
    /// deletion check.
    level: u32,
    phase: u32,
    indexed_cursor: u32,
    named_cursor: u32,
    mutated: bool,
    /// Legacy path: the set of all keys being iterated over.
    keys: InlineArray<HeapPtr<StringValue>>,
}

impl ForInIterator {
    fn new_legacy(
        cx: Context,
        object: Handle<ObjectValue>,
        keys: &[Handle<StringValue>],
    ) -> AllocResult<HeapPtr<ForInIterator>> {
        let size = Self::calculate_size_in_bytes(keys.len());
        let mut iterator = cx.alloc_uninit_with_size::<ForInIterator>(size)?;

        iterator.shape = cx.shapes.get(HeapItemKind::ForInIterator);
        iterator.object = *object;
        iterator.index = 0;
        iterator.enum_data = None;
        iterator.receiver_shape = None;
        iterator.receiver_epoch = 0;
        iterator.proto_epoch = 0;
        iterator.has_proto = false;
        iterator.level = 0;
        iterator.phase = 0;
        iterator.indexed_cursor = 0;
        iterator.named_cursor = 0;
        iterator.mutated = false;

        iterator.keys.init_with_uninit(keys.len());
        for (i, key) in keys.iter().enumerate() {
            iterator.keys.as_mut_slice()[i] = **key;
        }

        Ok(iterator)
    }

    fn new_fast(
        cx: Context,
        object: Handle<ObjectValue>,
        data: Handle<ValueVec>,
        receiver_epoch: u32,
        proto_epoch: u32,
        has_proto: bool,
    ) -> AllocResult<HeapPtr<ForInIterator>> {
        let size = Self::calculate_size_in_bytes(0);
        let mut iterator = cx.alloc_uninit_with_size::<ForInIterator>(size)?;

        iterator.shape = cx.shapes.get(HeapItemKind::ForInIterator);
        iterator.object = *object;
        iterator.index = 0;
        iterator.enum_data = Some(*data);
        iterator.receiver_shape = Some(object.shape_ptr());
        iterator.receiver_epoch = receiver_epoch;
        iterator.proto_epoch = proto_epoch;
        iterator.has_proto = has_proto;
        iterator.level = 0;
        iterator.phase = 0;
        iterator.indexed_cursor = 0;
        // Named keys of level 0 start after the header (see layout).
        let num_levels = data.get_unchecked(0).as_smi() as u32;
        iterator.named_cursor = 1 + (num_levels - 1) + num_levels;
        iterator.mutated = false;
        iterator.keys.init_with_uninit(0);

        Ok(iterator)
    }

    /// Create a new for-in iterator for the given object.
    pub fn new_for_object(
        mut cx: Context,
        object: Handle<ObjectValue>,
    ) -> EvalResult<HeapPtr<ForInIterator>> {
        if let Some(iterator) = Self::try_new_fast(cx, object)? {
            return Ok(iterator);
        }
        Self::new_legacy_for_object(cx, object)
    }

    /// Epochs that validate a cache entry / fast iterator for this
    /// receiver right now, or None if the receiver shape does not
    /// match the entry shape. Assumes the chain was registered for
    /// guard invalidation at fill time.
    fn current_epochs(
        object: Handle<ObjectValue>,
        entry_shape: HeapPtr<Shape>,
    ) -> Option<(u32, u32, bool)> {
        let shape = object.shape_ptr();
        if !shape.ptr_eq(&entry_shape) {
            return None;
        }
        let receiver_epoch = if shape.is_prototype_object() {
            shape.validity_epoch()
        } else {
            0
        };
        match shape.prototype_ptr() {
            Some(proto) => Some((receiver_epoch, proto.shape_ptr().validity_epoch(), true)),
            None => Some((receiver_epoch, 0, false)),
        }
    }

    fn try_new_fast(
        mut cx: Context,
        object: Handle<ObjectValue>,
    ) -> EvalResult<Option<HeapPtr<ForInIterator>>> {
        let shape = object.shape_ptr();
        if shape.is_map_mode()
            || shape.has_lazy_properties()
            || !kind_is_enumerable_fast(shape.kind())
        {
            return Ok(None);
        }

        // Cache lookup, newest first.
        let mut hit: Option<usize> = None;
        for (i, entry) in cx.for_in_enum_cache.iter().enumerate().rev() {
            if entry.shape.ptr_eq(&shape) {
                hit = Some(i);
                break;
            }
        }
        if let Some(i) = hit {
            let (receiver_epoch, proto_epoch, has_proto) = {
                let entry = &cx.for_in_enum_cache[i];
                match Self::current_epochs(object, entry.shape) {
                    Some(epochs)
                        if epochs.0 == entry.receiver_epoch
                            && epochs.1 == entry.proto_epoch
                            && epochs.2 == entry.has_proto =>
                    {
                        epochs
                    }
                    _ => {
                        // Stale entry: drop it and refill below.
                        cx.for_in_enum_cache.remove(i);
                        return Self::fill_fast(cx, object);
                    }
                }
            };
            let data = cx.for_in_enum_cache[i].data.to_handle();
            return Ok(Some(Self::new_fast(
                cx,
                object,
                data,
                receiver_epoch,
                proto_epoch,
                has_proto,
            )?));
        }

        Self::fill_fast(cx, object)
    }

    /// Build the enumeration data for this receiver's shape, insert it
    /// into the cache, and create a fast iterator. Returns None (take
    /// the legacy path) if any level of the chain is ineligible.
    fn fill_fast(
        mut cx: Context,
        mut object: Handle<ObjectValue>,
    ) -> EvalResult<Option<HeapPtr<ForInIterator>>> {
        // Walk the prototype chain through shape prototype pointers.
        // Bail on proxy/map-mode/lazy/exotic levels.
        let mut levels: Vec<Handle<ObjectValue>> = vec![object];
        loop {
            let current = *levels.last().unwrap();
            let shape = current.shape_ptr();
            if shape.is_map_mode()
                || shape.has_lazy_properties()
                || !kind_is_enumerable_fast(shape.kind())
            {
                return Ok(None);
            }
            match shape.prototype_ptr() {
                None => break,
                Some(proto) => levels.push(proto.to_handle()),
            }
        }

        // Register the chain for B3 guard invalidation so epoch checks
        // are sound. This may convert prototype shapes (allocating),
        // but does not change named property definitions.
        if object.shape_ptr().is_prototype_object() {
            object.request_own_validity_guard(cx)?;
        } else {
            object.request_prototype_validity_guard(cx)?;
        }

        // Re-validate eligibility after guard registration: conversion
        // to prototype shapes preserves map-mode/lazy/kind, so this is
        // only a debug assertion in practice.
        debug_assert!(levels.iter().all(|level| {
            let shape = level.shape_ptr();
            !shape.is_map_mode()
                && !shape.has_lazy_properties()
                && kind_is_enumerable_fast(shape.kind())
        }));

        let data = Self::build_enum_data(cx, &levels)?;
        let (receiver_epoch, proto_epoch, has_proto) =
            Self::current_epochs(object, object.shape_ptr()).unwrap();

        // Insert into the cache (bounded, oldest-first eviction).
        if cx.for_in_enum_cache.len() >= FOR_IN_ENUM_CACHE_CAPACITY {
            cx.for_in_enum_cache.remove(0);
        }
        cx.for_in_enum_cache.push(ForInEnumCacheEntry {
            shape: object.shape_ptr(),
            receiver_epoch,
            proto_epoch,
            has_proto,
            data: *data,
        });

        Ok(Some(Self::new_fast(
            cx,
            object,
            data,
            receiver_epoch,
            proto_epoch,
            has_proto,
        )?))
    }

    /// Enumeration data layout in a ValueVec:
    ///   [0]                    SMI number of levels L
    ///   [1 .. L]               prototype level objects (levels 1..L;
    ///                          level 0 is the iterator's receiver)
    ///   [L .. 2L]              SMI cumulative named-key end offset
    ///                          per level, relative to the named base
    ///   [2L ..]                named enumerable string keys, level
    ///                          by level, shadow-filtered
    /// Named base = 2L.
    fn build_enum_data(
        cx: Context,
        levels: &[Handle<ObjectValue>],
    ) -> AllocResult<Handle<ValueVec>> {
        let num_levels = levels.len();

        // First pass: count shadow-filtered enumerable named keys per
        // level. No heap allocation, so raw property keys stay valid.
        let mut boundaries: Vec<usize> = Vec::with_capacity(num_levels);
        {
            let mut visited: HashSet<PropertyKey> = HashSet::new();
            let mut total = 0usize;
            for level in levels {
                if level.shape_ptr().kind() == HeapItemKind::ArrayObject {
                    // Non-enumerable `length` shadows prototype keys.
                    visited.insert(*cx.names.length());
                }
                for def in level.shape_ptr().property_definitions_slice() {
                    if !def.key.is_string() {
                        continue;
                    }
                    if visited.insert(def.key) && def.attributes.is_enumerable() {
                        total += 1;
                    }
                }
                boundaries.push(total);
            }
        }

        let named_base = 2 * num_levels;
        let total_len = named_base + boundaries.last().copied().unwrap_or(0);
        let mut data = ValueVec::new(cx, total_len)?.to_handle();
        data.set_len(total_len);
        data.set_unchecked(0, Value::smi(num_levels as i32));
        for (i, level) in levels.iter().enumerate().skip(1) {
            data.set_unchecked(i, *level.as_value());
        }
        for (i, boundary) in boundaries.iter().enumerate() {
            data.set_unchecked(num_levels + i, Value::smi(*boundary as i32));
        }

        // Second pass: fill named keys. No heap allocation between
        // here and the end, so the visited set's raw keys stay valid;
        // level objects are re-read through handles after the one
        // allocation above.
        let mut visited: HashSet<PropertyKey> = HashSet::new();
        let mut cursor = named_base;
        for level in levels {
            if level.shape_ptr().kind() == HeapItemKind::ArrayObject {
                visited.insert(*cx.names.length());
            }
            for def in level.shape_ptr().property_definitions_slice() {
                if !def.key.is_string() {
                    continue;
                }
                if visited.insert(def.key) && def.attributes.is_enumerable() {
                    data.set_unchecked(cursor, def.key.as_string().into());
                    cursor += 1;
                }
            }
        }
        debug_assert_eq!(cursor, total_len);

        Ok(data)
    }

    fn new_legacy_for_object(
        cx: Context,
        object: Handle<ObjectValue>,
    ) -> EvalResult<HeapPtr<ForInIterator>> {
        // Walk prototype chain, collecting property keys that haven't already been visited
        let mut keys = vec![];
        let mut visited_keys = HashSet::new();
        let mut current_object = object;

        loop {
            let own_property_keys = current_object.own_property_keys(cx)?;
            for key in own_property_keys {
                if key.is_symbol() {
                    continue;
                }

                // Values returned from OwnPropertyKeys are either strings or symbols
                let key = key.as_string();

                // Skip keys that have already been seen, regardless of whether they are enumerable
                let property_key = PropertyKey::string_handle(cx, key)?;
                if !visited_keys.insert(property_key) {
                    continue;
                }

                // Only collect enumerable keys
                if let Some(property) = current_object.get_own_property(cx, property_key)? {
                    if property.is_enumerable() {
                        keys.push(key);
                    }
                }
            }

            // Collect keys from the parent object, if there is one
            match current_object.get_prototype_of(cx)? {
                None => break,
                Some(proto_object) => current_object = proto_object,
            }
        }

        Ok(Self::new_legacy(cx, object, &keys)?)
    }

    const KEYS_OFFSET: usize = std::mem::offset_of!(ForInIterator, keys);

    fn calculate_size_in_bytes(len: usize) -> usize {
        Self::KEYS_OFFSET + InlineArray::<HeapPtr<StringValue>>::calculate_size_in_bytes(len)
    }
}

impl Handle<ForInIterator> {
    /// Return the next string key in the iteration, or undefined if there are no more keys.
    pub fn next(&mut self, cx: Context) -> EvalResult<Value> {
        if self.enum_data.is_some() {
            return self.next_fast(cx);
        }

        let object = self.object.to_handle();

        // Find the next property that has not been deleted
        loop {
            if self.index >= self.keys.len() {
                return Ok(Value::undefined());
            }

            let key = self.keys.get_unchecked(self.index).to_handle();
            let property_key = PropertyKey::string_handle(cx, key)?;

            self.index += 1;

            // Check if property was deleted, otherwise skip it
            if object.has_property(cx, property_key)? {
                return Ok(*key.as_value());
            }
        }
    }

    fn level_object(&self, data: HeapPtr<ValueVec>, level: u32) -> Handle<ObjectValue> {
        if level == 0 {
            self.object.to_handle()
        } else {
            data.get_unchecked(level as usize).as_object().to_handle()
        }
    }

    /// Whether an earlier level currently has the given indexed
    /// property (enumerable or not), shadowing this level's key.
    fn indexed_shadowed(&self, data: HeapPtr<ValueVec>, level: u32, index: u32) -> bool {
        for earlier in 0..level {
            let object = self.level_object(data, earlier);
            let array_properties = object.array_properties();
            let present = if let Some(dense) = array_properties.as_dense_opt() {
                index < dense.len() && !dense.is_hole(index)
            } else {
                array_properties.as_sparse().contains_key(&index)
            };
            if present {
                return true;
            }
        }
        false
    }

    fn next_fast(&mut self, mut cx: Context) -> EvalResult<Value> {
        // Deletion fast-path validation: while shape + epochs match,
        // no cached named key can have been deleted or made
        // non-enumerable. Once invalidated, stay invalidated and use
        // the legacy has_property check for remaining named keys.
        if !self.mutated {
            let object = self.object.to_handle();
            let valid = match self.receiver_shape {
                Some(shape) => match ForInIterator::current_epochs(object, shape) {
                    Some((receiver_epoch, proto_epoch, has_proto)) => {
                        receiver_epoch == self.receiver_epoch
                            && proto_epoch == self.proto_epoch
                            && has_proto == self.has_proto
                    }
                    None => false,
                },
                None => false,
            };
            if !valid {
                self.mutated = true;
            }
        }

        loop {
            let data = self.enum_data.unwrap();
            let num_levels = data.get_unchecked(0).as_smi() as u32;
            if self.level >= num_levels {
                return Ok(Value::undefined());
            }
            let named_base = 2 * num_levels;

            if self.phase == 0 {
                // Lazy indexed keys from the live array properties.
                let level_object = self.level_object(data, self.level);
                let array_properties = level_object.array_properties();
                let mut found: Option<u32> = None;
                if let Some(dense) = array_properties.as_dense_opt() {
                    let len = dense.len();
                    let mut index = self.indexed_cursor;
                    while index < len {
                        if !dense.is_hole(index)
                            && !self.indexed_shadowed(data, self.level, index)
                        {
                            found = Some(index);
                            break;
                        }
                        index += 1;
                    }
                    self.indexed_cursor = found.map_or(len, |index| index + 1);
                } else {
                    // Sparse: smallest enumerable key at or after the
                    // cursor. O(capacity) per key; sparse for-in is
                    // rare and this avoids materializing sorted keys.
                    let sparse = array_properties.as_sparse();
                    let mut best: Option<u32> = None;
                    for (index, property) in sparse.iter_gc_unsafe() {
                        if index >= self.indexed_cursor
                            && property.flags().is_enumerable()
                            && best.is_none_or(|best| index < best)
                        {
                            best = Some(index);
                        }
                    }
                    if let Some(index) = best {
                        self.indexed_cursor = index + 1;
                        if !self.indexed_shadowed(data, self.level, index) {
                            found = Some(index);
                        } else {
                            // Shadowed: keep scanning this level.
                            continue;
                        }
                    } else {
                        self.indexed_cursor = u32::MAX;
                    }
                }

                match found {
                    Some(index) => {
                        // Index keys are yielded as strings. This is
                        // the one allocation per indexed key, as in
                        // the legacy path (which allocated up front).
                        let key = cx.alloc_string(&index.to_string())?;
                        return Ok(*key.as_value());
                    }
                    None => {
                        self.phase = 1;
                        continue;
                    }
                }
            }

            // Named keys for this level from the cached data.
            let boundary = data
                .get_unchecked((num_levels + self.level) as usize)
                .as_smi() as u32;
            let level_end = named_base + boundary;
            if self.named_cursor < level_end {
                let key_value = *data.get_unchecked(self.named_cursor as usize);
                self.named_cursor += 1;
                if !self.mutated {
                    return Ok(key_value);
                }
                // Mutation detected: legacy deletion check.
                let key = key_value.as_string().to_handle();
                let property_key = PropertyKey::string_handle(cx, key)?;
                if self.object.to_handle().has_property(cx, property_key)? {
                    return Ok(key_value);
                }
                continue;
            }

            // Advance to the next prototype level.
            self.level += 1;
            self.phase = 0;
            self.indexed_cursor = 0;
            if self.level < num_levels {
                let prev_boundary = data
                    .get_unchecked((num_levels + self.level - 1) as usize)
                    .as_smi() as u32;
                self.named_cursor = named_base + prev_boundary;
            }
        }
    }
}

impl HeapItem for ForInIterator {
    fn byte_size(for_in_iterator: HeapPtr<Self>) -> usize {
        ForInIterator::calculate_size_in_bytes(for_in_iterator.keys.len())
    }

    fn visit_pointers(mut for_in_iterator: HeapPtr<Self>, visitor: &mut impl HeapVisitor) {
        visitor.visit_pointer(&mut for_in_iterator.shape);
        visitor.visit_pointer(&mut for_in_iterator.object);
        visitor.visit_pointer_opt(&mut for_in_iterator.enum_data);
        visitor.visit_pointer_opt(&mut for_in_iterator.receiver_shape);

        for key in for_in_iterator.keys.as_mut_slice() {
            visitor.visit_pointer(key);
        }
    }
}
