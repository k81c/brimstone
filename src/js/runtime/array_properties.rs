use crate::{
    impl_hash_map_instance,
    runtime::{
        Context, Handle, HeapItemKind, HeapPtr, Value,
        alloc_error::AllocResult,
        collections::{BsHashMapField, HashDosResistantHasher, HashMapInstance, InlineArray},
        gc::{HeapItem, HeapVisitor, IsHeapItem},
        object_value::ObjectValue,
        property::{HeapProperty, Property},
        shape::Shape,
    },
};

// Properties keyed by array index. Back by dense array when possible, otherwise transition to
// sparse array represented by map.
#[repr(C)]
pub struct ArrayProperties {
    shape: HeapPtr<Shape>,
}

// Maximum length that can be backed by a dense array. Longer arrays are always sparse.
pub const MAX_DENSE_ARRAY_LENGTH: u32 = 1 << 24;

// Arrays grown up to this length always stay dense, regardless of how many holes they contain.
const MIN_SPARSE_ARRAY_LENGTH: u32 = 1024;

// When growing a dense array beyond its capacity, stay dense only if at least 1/8 of the array
// would be filled.
const SPARSE_DENSITY_RATIO: u32 = 8;

// Convert a sparse array back to dense once at least 1/4 of the array is filled. The 1/4 vs 1/8
// difference prevents oscillation between representations.
const DENSE_DENSITY_RATIO: u32 = 4;

impl HeapPtr<ArrayProperties> {
    #[inline]
    pub fn is_dense(&self) -> bool {
        self.shape.kind() == HeapItemKind::DenseArrayProperties
    }

    #[inline]
    pub fn as_dense(&self) -> HeapPtr<DenseArrayProperties> {
        self.cast()
    }

    #[inline]
    pub fn as_sparse(&self) -> HeapPtr<SparseArrayPropertiesMap> {
        self.cast()
    }

    #[inline]
    pub fn as_dense_opt(&self) -> Option<HeapPtr<DenseArrayProperties>> {
        if self.shape.kind() == HeapItemKind::DenseArrayProperties {
            Some(self.as_dense())
        } else {
            None
        }
    }

    pub fn array_length(&self) -> u32 {
        if let Some(dense_properties) = self.as_dense_opt() {
            dense_properties.len()
        } else {
            self.as_sparse().array_length()
        }
    }

    /// Whether any array-index property is present (dense holes do not count). GC-unsafe in the
    /// same sense as the dense iterator: caller must ensure no GC occurs while scanning.
    pub fn has_index_properties(&self) -> bool {
        if let Some(dense_properties) = self.as_dense_opt() {
            dense_properties.has_non_hole()
        } else {
            self.as_sparse().len() != 0
        }
    }

    pub fn get_property(&self, cx: Context, array_index: u32) -> Option<Property> {
        if let Some(dense_properties) = self.as_dense_opt() {
            if array_index >= dense_properties.len() {
                return None;
            }

            let value = dense_properties.get_unchecked(array_index);
            if value.is_empty() {
                return None;
            }

            Some(Property::default_data(value.to_handle(cx)))
        } else {
            let sparse_properties = self.as_sparse();
            sparse_properties
                .get(&array_index)
                .map(|property| Property::from_heap(cx, property))
        }
    }

    pub fn remove_property(&self, array_index: u32) {
        if let Some(mut dense_properties) = self.as_dense_opt() {
            // Guard the bounds so the shared default (empty) dense
            // properties are never mutated through this path.
            if array_index < dense_properties.len() {
                dense_properties.set_unchecked(array_index, Value::empty());
            }
        } else {
            let mut sparse_properties = self.as_sparse();
            sparse_properties.remove(&array_index);
        }
    }
}

impl ArrayProperties {
    /// Expand an object's dense properties to have at least enough room for the new length.
    #[inline]
    fn grow_dense_properties(
        cx: Context,
        mut object: Handle<ObjectValue>,
        new_length: u32,
    ) -> AllocResult<()> {
        let mut dense_properties = object.array_properties().as_dense();
        let old_length = dense_properties.len();

        // Only expand if new length doesn't fit in current capacity
        let old_capacity = dense_properties.capacity();
        if new_length <= old_capacity {
            // Fill added range with emptys
            dense_properties.set_len(new_length);
            dense_properties.set_empty_range(old_length, new_length);
            return Ok(());
        }

        // Capacity must be at least doubled, but is capped by max dense length
        debug_assert!(new_length <= MAX_DENSE_ARRAY_LENGTH);
        let new_capacity =
            u32::max(old_capacity.saturating_mul(2), new_length).min(MAX_DENSE_ARRAY_LENGTH);

        // Save old dense properties before allocation
        let dense_properties = dense_properties.to_handle();

        // Create new dense array properties, ensure that no allocation happens after this point
        // otherwise we could try to GC a partially initialized array.
        let mut new_dense_properties = DenseArrayProperties::new(cx, new_capacity)?;
        new_dense_properties.kind = dense_properties.kind;
        new_dense_properties.set_len(new_length);

        // Copy raw slots from old array to new array (same elements kind)
        new_dense_properties.array.as_mut_slice()[..(old_length as usize)]
            .copy_from_slice(&dense_properties.array.as_slice()[..(old_length as usize)]);

        // Add empty values into rest of new buffer
        new_dense_properties.set_empty_range(old_length, new_capacity);

        object.set_array_properties(new_dense_properties.cast());

        Ok(())
    }

    #[inline]
    fn shrink_dense_properties(
        cx: Context,
        mut object: Handle<ObjectValue>,
        new_length: u32,
    ) -> AllocResult<()> {
        let mut dense_properties = object.array_properties().as_dense();

        // Only shrink backing array if it would be less than one half filled
        if new_length >= (dense_properties.capacity() / 2) {
            dense_properties.set_len(new_length);
            return Ok(());
        }

        // Save old dense properties before allocation
        let dense_properties = dense_properties.to_handle();

        // Create new dense array properties, ensure that no allocation happens after this point
        // otherwise we could try to GC a partially initialized array.
        let mut new_dense_properties = DenseArrayProperties::new(cx, new_length)?;
        new_dense_properties.kind = dense_properties.kind;
        new_dense_properties.set_len(new_length);

        // Copy raw slots from old array to new array (same elements kind)
        new_dense_properties.array.as_mut_slice()[..(new_length as usize)]
            .copy_from_slice(&dense_properties.array.as_slice()[..(new_length as usize)]);

        object.set_array_properties(new_dense_properties.cast());

        Ok(())
    }

    fn transition_to_sparse_properties(
        cx: Context,
        mut object: Handle<ObjectValue>,
    ) -> AllocResult<()> {
        let dense_properties = object.array_properties().as_dense().to_handle();

        // Initial sparse map size is the number of non-empty properties
        let num_non_empty_properties = dense_properties.count_non_hole();
        let new_capacity = SparseArrayPropertiesMap::min_capacity_needed(num_non_empty_properties);
        let mut sparse_properties = SparseArrayPropertiesMap::new_with_array_length(
            cx,
            new_capacity,
            dense_properties.len(),
            /* has_non_dense_property */ false,
        )?;

        // Share handle across iterations
        let mut value_handle = Handle::<Value>::empty(cx);

        // Can reference internal pointer to map since loop does not allocate on managed heap,
        // map was initialized with the capacity to fit all elements.
        for (index, value) in dense_properties.iter_gc_unsafe().enumerate() {
            if !value.is_empty() {
                value_handle.replace(value);
                sparse_properties.insert_without_growing(
                    index as u32,
                    Property::default_data(value_handle).to_heap(),
                );
            }
        }

        object.set_array_properties(sparse_properties.cast());

        Ok(())
    }

    /// Whether growing a dense array to the new length should convert it to sparse properties.
    fn should_transition_to_sparse(
        dense_properties: HeapPtr<DenseArrayProperties>,
        new_length: u32,
    ) -> bool {
        if new_length > MAX_DENSE_ARRAY_LENGTH {
            return true;
        }

        // Growing within the current capacity requires no allocation so always stay dense
        if new_length <= dense_properties.capacity() {
            return false;
        }

        if new_length <= MIN_SPARSE_ARRAY_LENGTH {
            return false;
        }

        // Otherwise stay dense only if enough of the array would be filled
        let num_filled = dense_properties.count_non_hole() as u32;

        num_filled < new_length / SPARSE_DENSITY_RATIO
    }

    /// Whether a sparse array that is about to have a property added should convert back to a
    /// dense array with the given length.
    fn should_transition_to_dense(
        sparse_properties: HeapPtr<SparseArrayPropertiesMap>,
        new_length: u32,
    ) -> bool {
        if sparse_properties.has_non_dense_property() || new_length > MAX_DENSE_ARRAY_LENGTH {
            return false;
        }

        (sparse_properties.len() as u32).saturating_add(1) >= new_length / DENSE_DENSITY_RATIO
    }

    /// Convert sparse properties back to a dense array of the given length.
    fn transition_to_dense_properties(
        cx: Context,
        mut object: Handle<ObjectValue>,
        new_length: u32,
    ) -> AllocResult<()> {
        let mut dense_properties = DenseArrayProperties::new(cx, new_length)?;
        dense_properties.set_len(new_length);
        dense_properties.set_empty_range(0, new_length);

        // No allocations occur, safe to iterate directly
        let sparse_properties = object.array_properties().as_sparse();
        for (index, property) in sparse_properties.iter_gc_unsafe() {
            dense_properties.set_unchecked(index, property.value());
        }

        object.set_array_properties(dense_properties.cast());

        Ok(())
    }

    // Resize array properties to match a new array length, potentially expanding and adding empty
    // values, or shrinking and removing existing values.
    //
    // Properties are removed in descending numerical order, and removal can fail if the property
    // is not configurable. In this case set the new length to have that property at the end of the
    // array, stop deleting other properties, and return false.
    //
    // Returns return true on success.
    pub fn set_len(
        cx: Context,
        mut object: Handle<ObjectValue>,
        new_length: u32,
    ) -> AllocResult<bool> {
        let array_properties = object.array_properties();
        if let Some(dense_properties) = array_properties.as_dense_opt() {
            let array_length = dense_properties.len();
            if new_length > array_length {
                if new_length > MAX_DENSE_ARRAY_LENGTH {
                    // Too long to be dense, fall back to sparse properties
                    Self::transition_to_sparse_properties(cx, object)?;
                    Self::set_len(cx, object, new_length)
                } else {
                    // Otherwise assume the new length is a presizing hint and stay dense
                    Self::grow_dense_properties(cx, object, new_length)?;
                    Ok(true)
                }
            } else if new_length < array_length {
                // All properties are configurable so can always shrink directly to new length
                Self::shrink_dense_properties(cx, object, new_length)?;
                Ok(true)
            } else {
                // Length is unchanged
                Ok(true)
            }
        } else {
            let mut sparse_properties = array_properties.as_sparse();

            // Sparse expand case is easy, we simply set the new length
            if new_length >= sparse_properties.array_length() {
                sparse_properties.set_array_length(new_length);
                return Ok(true);
            }

            // Save behind handle before allocating
            let sparse_properties = sparse_properties.to_handle();

            // In sparse removal case we must first find the last non-configurable property.
            // Can use stored property directly since loop does not allocate.
            let mut last_non_configurable_index = None;
            for (index, stored_property) in sparse_properties.iter_gc_unsafe() {
                if index < new_length {
                    continue;
                }
                if !stored_property.is_configurable() {
                    if index >= last_non_configurable_index.unwrap_or(index) {
                        last_non_configurable_index = Some(index);
                    }
                }
            }

            let new_length = if let Some(last_index) = last_non_configurable_index {
                last_index + 1
            } else {
                new_length
            };

            // Calculate number of properties that will be kept so that we can create new map with
            // appropriate size.
            let num_properties_left = sparse_properties
                .iter_gc_unsafe()
                .filter(|(index, _)| *index < new_length)
                .count();
            let new_capacity = SparseArrayPropertiesMap::min_capacity_needed(num_properties_left);
            let mut new_sparse_properties = SparseArrayPropertiesMap::new_with_array_length(
                cx,
                new_capacity,
                new_length,
                sparse_properties.has_non_dense_property(),
            )?;

            // Create a new map with non-truncated values. Can use stored property directly since
            // loop does not allocate on managed heap as map has capacity for all properties.
            for (index, stored_property) in sparse_properties.iter_gc_unsafe() {
                if index < new_length {
                    new_sparse_properties.insert_without_growing(index, stored_property.clone());
                }
            }

            object.set_array_properties(new_sparse_properties.cast());

            Ok(last_non_configurable_index.is_none())
        }
    }

    pub fn set_property(
        cx: Context,
        object: Handle<ObjectValue>,
        array_index: u32,
        property: Property,
    ) -> AllocResult<()> {
        let array_properties = object.array_properties();
        if let Some(mut dense_properties) = array_properties.as_dense_opt() {
            if !property.is_allowed_as_dense_array_property() {
                // Property must have the correct attributes to be added as dense property.
                // Otherwise transition to sparse properties and add new property.
                Self::transition_to_sparse_properties(cx, object)?;
                Self::set_property(cx, object, array_index, property)?;
            } else if array_index >= dense_properties.len() {
                // Transition if growing the array would leave it too long or too sparse
                if Self::should_transition_to_sparse(dense_properties, array_index + 1) {
                    Self::transition_to_sparse_properties(cx, object)?;
                } else {
                    Self::grow_dense_properties(cx, object, array_index + 1)?;
                }

                Self::set_property(cx, object, array_index, property)?;
            } else {
                dense_properties.set_unchecked(array_index, *property.value());
            }
        } else {
            let mut sparse_properties = array_properties.as_sparse();

            // Hole values are not written into the sparse array, only the length is updated if
            // needed.
            if property.value().is_empty() {
                if array_index >= sparse_properties.array_length() {
                    sparse_properties.set_array_length(array_index + 1);
                }

                return Ok(());
            }

            let new_length = u32::max(sparse_properties.array_length(), array_index + 1);

            // Transition back to dense properties once the array becomes dense enough
            if property.is_allowed_as_dense_array_property()
                && Self::should_transition_to_dense(sparse_properties, new_length)
            {
                Self::transition_to_dense_properties(cx, object, new_length)?;
                return Self::set_property(cx, object, array_index, property);
            }

            if array_index >= sparse_properties.array_length() {
                sparse_properties.set_array_length(array_index + 1);
            }

            let mut sparse_map_field = SparseMapField(object);
            let mut sparse_properties = sparse_map_field.maybe_grow_for_insertion(cx)?;

            // A property that cannot be stored densely permanently prevents converting back to
            // dense properties.
            if !property.is_allowed_as_dense_array_property() {
                sparse_properties.set_has_non_dense_property();
            }

            sparse_properties.insert_without_growing(array_index, property.to_heap());
        }

        Ok(())
    }
}

/// Elements kind of a dense array, following the usual one-way lattice
/// PACKED_SMI -> PACKED_DOUBLE -> PACKED_ELEMENTS. The kind only ever
/// transitions upwards (towards `Elements`) when a stored value does not
/// fit the current kind; it never transitions back down for a live array.
///
/// Every slot is eight bytes regardless of kind, so a transition never
/// allocates. Slots use the `Value` encoding of the element in every
/// kind, and holes are `Value::empty()` in every kind. The kind is
/// therefore a guarantee about the element types rather than a
/// different slot format:
/// - `Smi`: every element is a SMI (payload in the low 32 bits).
/// - `Double`: every element is a number; integral elements may be
///   stored either as SMIs or as double-encoded `Value`s (the
///   non-canonical double form the JIT's delayed canonicalization also
///   produces), so a SMI store fits every kind and generated-code
///   stores only dispatch on the kind for non-SMI values.
/// - `Elements`: any `Value`.
///
/// Keeping the `Value` encoding in all kinds makes element loads
/// identical in generated code for all kinds (no per-load kind
/// dispatch or decode in the baseline JIT; a raw-payload encoding
/// measured 10-39% slower on numeric kernels for exactly that
/// dispatch), and transitions only change the kind field because the
/// slots are already valid `Value`s of the wider kind. Stores validate
/// that the value fits the kind, transitioning upwards when it does
/// not. Numeric equality, hashing, and property-key conversion treat
/// a double-encoded integral element as the same number as the
/// corresponding SMI.
///
/// The GC only visits slots of `Elements` arrays; SMI and double slots
/// contain no pointers. Note the slots are not packed to four bytes for
/// SMIs: that would make transitions reallocating, which every store
/// path (including generated code) would have to handle.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[repr(u32)]
pub enum ElementsKind {
    Smi = 0,
    Double = 1,
    Elements = 2,
}

impl ElementsKind {
    #[inline]
    fn from_u32(kind: u32) -> ElementsKind {
        match kind {
            0 => ElementsKind::Smi,
            1 => ElementsKind::Double,
            _ => ElementsKind::Elements,
        }
    }

    /// Raw slot bits representing a hole (the same in every kind).
    #[inline]
    pub(crate) fn hole_bits(self) -> u64 {
        Value::empty().as_raw_bits()
    }
}

/// Whether storing a non-SMI number transitions a dense array to the
/// `Double` kind instead of straight to `Elements`. Kept as a named
/// constant so the SMI and double slices of the lattice can be measured
/// (and reverted) independently.
const DOUBLE_KIND_ENABLED: bool = true;

#[repr(C)]
pub struct DenseArrayProperties {
    shape: HeapPtr<Shape>,
    // Number of elements stored in this array so far
    len: u32,
    // ElementsKind of the slots, as its u32 discriminant. This field
    // occupies what was previously padding after `len`, so the header
    // size and every other field offset are unchanged.
    kind: u32,
    // Raw element slots, total size is the capacity of the array. The
    // interpretation of each slot depends on `kind` (see ElementsKind).
    array: InlineArray<u64>,
}

const DENSE_ARRAY_DATA_OFFSET: usize = std::mem::offset_of!(DenseArrayProperties, array);

/// Dense array properties header size / field offsets for JIT
/// generated code (inline array allocation): shape at 0, length at
/// `DENSE_ARRAY_LEN_OFFSET`, elements kind at
/// `DENSE_ARRAY_KIND_OFFSET`, capacity (InlineArray length) at
/// `DENSE_ARRAY_CAPACITY_OFFSET`, elements at the header size. Inline
/// allocation zeroes the length and kind together, which is exactly the
/// empty SMI-kind array.
pub(crate) const DENSE_ARRAY_HEADER_SIZE: usize =
    DENSE_ARRAY_DATA_OFFSET + std::mem::size_of::<usize>();
pub(crate) const DENSE_ARRAY_LEN_OFFSET: usize = std::mem::offset_of!(DenseArrayProperties, len);
pub(crate) const DENSE_ARRAY_KIND_OFFSET: usize =
    std::mem::offset_of!(DenseArrayProperties, kind);
pub(crate) const DENSE_ARRAY_CAPACITY_OFFSET: usize =
    std::mem::offset_of!(DenseArrayProperties, array);

// Generated code hard-codes these offsets (len@8, kind@12, capacity@16,
// data@24); keep the layout honest if the struct ever changes.
const _: () = assert!(DENSE_ARRAY_LEN_OFFSET == 8);
const _: () = assert!(DENSE_ARRAY_KIND_OFFSET == 12);
const _: () = assert!(DENSE_ARRAY_CAPACITY_OFFSET == 16);
const _: () = assert!(DENSE_ARRAY_HEADER_SIZE == 24);

impl DenseArrayProperties {
    pub fn new(cx: Context, capacity: u32) -> AllocResult<HeapPtr<DenseArrayProperties>> {
        // Size of a dense array with the given capacity, in bytes
        let size = Self::calculate_size_in_bytes(capacity as usize);
        let mut object = cx.alloc_uninit_with_size::<DenseArrayProperties>(size)?;

        object.shape = cx.shapes.get(HeapItemKind::DenseArrayProperties);
        object.len = 0;
        // An empty array is vacuously all-SMI; the first store that does
        // not fit transitions the kind upwards.
        object.kind = ElementsKind::Smi as u32;
        object.array.init_with_uninit(capacity as usize);

        Ok(object)
    }

    fn calculate_size_in_bytes(capacity: usize) -> usize {
        DENSE_ARRAY_DATA_OFFSET + InlineArray::<u64>::calculate_size_in_bytes(capacity)
    }

    #[inline]
    pub fn shape_ptr(&self) -> HeapPtr<Shape> {
        self.shape
    }

    #[inline]
    pub fn len(&self) -> u32 {
        self.len
    }

    #[inline]
    fn set_len(&mut self, len: u32) {
        self.len = len;
    }

    #[inline]
    fn capacity(&self) -> u32 {
        self.array.len() as u32
    }

    #[inline]
    pub fn elements_kind(&self) -> ElementsKind {
        ElementsKind::from_u32(self.kind)
    }

    #[inline]
    fn raw_slot(&self, index: u32) -> u64 {
        *(self.array.get_unchecked(index as usize))
    }

    #[inline]
    fn set_raw_slot(&mut self, index: u32, bits: u64) {
        *(self.array.get_unchecked_mut(index as usize)) = bits;
    }

    /// Whether the slot at `index` is a hole, without decoding it.
    #[inline]
    pub fn is_hole(&self, index: u32) -> bool {
        self.raw_slot(index) == self.elements_kind().hole_bits()
    }

    #[inline]
    fn has_non_hole(&self) -> bool {
        let hole = self.elements_kind().hole_bits();
        self.array.as_slice()[..self.len() as usize]
            .iter()
            .any(|&slot| slot != hole)
    }

    #[inline]
    pub fn count_non_hole(&self) -> usize {
        let hole = self.elements_kind().hole_bits();
        self.array.as_slice()[..self.len() as usize]
            .iter()
            .filter(|&&slot| slot != hole)
            .count()
    }

    /// Decode the slot at `index` to a `Value`. Slots use the `Value`
    /// encoding in every kind, so this is a plain load; holes are
    /// `Value::empty()`.
    #[inline]
    pub fn get_unchecked(&self, index: u32) -> Value {
        Value::from_raw_bits(self.raw_slot(index))
    }

    /// The tightest kind that can store `value` (which must not be the
    /// empty/hole value).
    #[inline]
    fn required_kind(value: Value) -> ElementsKind {
        if value.is_smi() {
            ElementsKind::Smi
        } else if DOUBLE_KIND_ENABLED && value.is_number() {
            ElementsKind::Double
        } else {
            ElementsKind::Elements
        }
    }

    /// Encode `value` as a raw slot of `kind`. The caller must have
    /// already transitioned to a kind that can store the value; encoding
    /// a value into a wider kind than it requires is supported (SMI into
    /// double/elements, number into elements).
    #[inline]
    fn encode_slot(kind: ElementsKind, value: Value) -> u64 {
        match kind {
            ElementsKind::Smi => {
                debug_assert!(value.is_smi());
                value.as_raw_bits()
            }
            ElementsKind::Double => {
                debug_assert!(value.is_number());
                // SMIs stay SMIs in a double array; only the guarantee
                // widens to all numbers.
                value.as_raw_bits()
            }
            ElementsKind::Elements => value.as_raw_bits(),
        }
    }

    /// Transition the elements kind upwards in place. Never allocates
    /// and never rewrites slots (all kinds use eight-byte `Value`-
    /// encoded slots, and every slot of the narrower kind is already a
    /// valid element of the wider kind), so this is safe on any store
    /// path; generated code bumps the kind field inline.
    pub fn transition_to(&mut self, new_kind: ElementsKind) {
        if new_kind > self.elements_kind() {
            self.kind = new_kind as u32;
        }
    }

    /// Set the elements kind of a fresh array whose slots in
    /// `[0, len)` are all holes (or whose length is zero). Holes use
    /// the same bits in every kind, so adopting is just setting the
    /// kind field. This avoids a transition on the first store when a
    /// result array's element type is known up front (fusion/slice/
    /// splice results adopt the source kind; string/object results
    /// adopt `Elements`). Does nothing if the array already has
    /// elements, which a custom species constructor could have
    /// installed in a slice/splice result.
    pub fn adopt_fresh_kind(&mut self, kind: ElementsKind) {
        if self.has_non_hole() {
            return;
        }
        self.kind = kind as u32;
    }

    /// Set the elements kind of an array the caller just created with
    /// `array_create` (all holes, no species constructor ran), without
    /// the O(len) scan `adopt_fresh_kind` needs for species results.
    pub fn set_fresh_kind(&mut self, kind: ElementsKind) {
        debug_assert!(!self.has_non_hole());
        self.kind = kind as u32;
    }

    /// Store `value` at `index`, transitioning the elements kind
    /// upwards first if the value does not fit the current kind. The
    /// empty value stores a hole and never transitions.
    #[inline]
    pub fn set_unchecked(&mut self, index: u32, value: Value) {
        if value.is_empty() {
            let hole = self.elements_kind().hole_bits();
            self.set_raw_slot(index, hole);
            return;
        }

        let required = Self::required_kind(value);
        if required > self.elements_kind() {
            self.transition_to(required);
        }

        let bits = Self::encode_slot(self.elements_kind(), value);
        self.set_raw_slot(index, bits);
    }

    /// Append an element if `index` is equal to the current length and there is room for the new
    /// element without growing the backing array. Returns whether the value was appended.
    #[inline]
    pub fn try_append(&mut self, index: u32, value: Value) -> bool {
        let len = self.len();
        if index != len || len >= self.capacity() {
            return false;
        }

        self.set_unchecked(len, value);
        self.set_len(len + 1);

        true
    }

    /// Copy `count` elements starting at `start_index` to the range starting at `dest_index`. The
    /// ranges may overlap. Raw slots are copied, which is exact because
    /// source and destination share this array's elements kind.
    #[inline]
    /// Raw slots in `[0, len)`. Slots use the `Value` encoding in
    /// every kind (see `ElementsKind`), so kernels can scan them
    /// directly: a SMI payload is the low 32 bits, a double is
    /// `f64::from_bits(!slot)`, and a hole is `Value::empty()` bits.
    #[inline]
    pub fn raw_slots(&self) -> &[u64] {
        &self.array.as_slice()[..self.len() as usize]
    }

    #[inline]
    pub fn raw_slots_mut(&mut self) -> &mut [u64] {
        let len = self.len() as usize;
        &mut self.array.as_mut_slice()[..len]
    }

    /// Reverse the slots in `[0, len)` in place. Holes mirror to the
    /// symmetric position, matching `Array.prototype.reverse` on a
    /// fast dense array (whose prototype chain cannot fill holes).
    pub fn reverse_slots(&mut self) {
        self.raw_slots_mut().reverse();
    }

    /// Fill `[start_index, end_index)` with `value`, transitioning
    /// the kind once if the value does not fit. The caller guarantees
    /// the range is within `[0, len]`.
    pub fn fill_range(&mut self, start_index: u32, end_index: u32, value: Value) {
        debug_assert!(start_index <= end_index && end_index <= self.len());
        if start_index == end_index {
            return;
        }
        let required = Self::required_kind(value);
        if required > self.elements_kind() {
            self.transition_to(required);
        }
        let bits = Self::encode_slot(self.elements_kind(), value);
        self.raw_slots_mut()[start_index as usize..end_index as usize].fill(bits);
    }

    pub fn copy_within(&mut self, start_index: u32, dest_index: u32, count: u32) {
        debug_assert!(start_index + count <= self.len());
        debug_assert!(dest_index + count <= self.len());

        self.array.as_mut_slice().copy_within(
            (start_index as usize)..((start_index + count) as usize),
            dest_index as usize,
        );
    }

    #[inline]
    fn set_empty_range(&mut self, start_index: u32, end_index: u32) {
        let hole = self.elements_kind().hole_bits();
        self.array.as_mut_slice()[(start_index as usize)..(end_index as usize)].fill(hole);
    }

    /// Force the array to the `Elements` kind and return its slots as a
    /// slice of `Value`s. Used by the varargs call path, which needs a
    /// contiguous `&[Value]`; the kind change is not observable.
    pub fn as_value_slice(&mut self) -> &[Value] {
        self.transition_to(ElementsKind::Elements);
        let slots = &self.array.as_slice()[..self.len() as usize];
        // SAFETY: Value is repr(transparent) over NonZeroU64, and every
        // Elements-kind slot in [0, len) holds a valid Value bit pattern
        // (a stored value or the empty/hole value), which is non-zero.
        unsafe { std::slice::from_raw_parts(slots.as_ptr().cast::<Value>(), slots.len()) }
    }

    /// An iterator over the values of this dense array which is not GC safe. Caller must ensure
    /// that a GC cannot occur while the iterator is in use.
    #[inline]
    fn iter_gc_unsafe(&self) -> impl Iterator<Item = Value> + '_ {
        (0..self.len()).map(move |index| self.get_unchecked(index))
    }
}

impl Handle<DenseArrayProperties> {
    #[inline]
    pub fn iter(&self) -> DenseArrayPropertiesIter {
        DenseArrayPropertiesIter { dense_array_properties: *self, current: 0, len: self.len() }
    }
}

pub struct DenseArrayPropertiesIter {
    dense_array_properties: Handle<DenseArrayProperties>,
    current: u32,
    len: u32,
}

impl Iterator for DenseArrayPropertiesIter {
    type Item = Value;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.current == self.len {
            None
        } else {
            let value = self.dense_array_properties.get_unchecked(self.current);
            self.current += 1;
            Some(value)
        }
    }
}

impl_hash_map_instance!(
    SparseArrayPropertiesMap,
    u32,
    HeapProperty,
    HashDosResistantHasher,
    SparseArrayPropertiesExtraStorage
);

/// Extra header data for a sparse properties map, storing the length of the array.
pub struct SparseArrayPropertiesExtraStorage {
    array_length: u32,
    /// Whether a property that is not allowed as a dense array property was ever inserted. Once
    /// set the array can never transition back to dense properties.
    has_non_dense_property: bool,
}

impl SparseArrayPropertiesMap {
    /// Create a sparse properties map with the given capacity and array length.
    ///
    /// This is the only SparseArrayPropertiesMap creation function that should be used.
    fn new_with_array_length(
        cx: Context,
        capacity: usize,
        array_length: u32,
        has_non_dense_property: bool,
    ) -> AllocResult<HeapPtr<SparseArrayPropertiesMap>> {
        let mut map = Self::new(cx, capacity)?;

        *map.extra_data_mut() =
            SparseArrayPropertiesExtraStorage { array_length, has_non_dense_property };

        Ok(map)
    }

    fn array_length(&self) -> u32 {
        self.extra_data().array_length
    }

    fn set_array_length(&mut self, array_length: u32) {
        self.extra_data_mut().array_length = array_length;
    }

    fn has_non_dense_property(&self) -> bool {
        self.extra_data().has_non_dense_property
    }

    fn set_has_non_dense_property(&mut self) {
        self.extra_data_mut().has_non_dense_property = true;
    }

    pub fn ordered_keys(&self) -> Vec<u32> {
        let mut indexes_array = self.keys_gc_unsafe().collect::<Vec<_>>();
        indexes_array.sort();

        indexes_array
    }
}

struct SparseMapField(Handle<ObjectValue>);

impl BsHashMapField<SparseArrayPropertiesMap> for SparseMapField {
    #[inline]
    fn get(&self, _: Context) -> HeapPtr<SparseArrayPropertiesMap> {
        self.0.array_properties().as_sparse()
    }

    fn set_new(
        &mut self,
        cx: Context,
        capacity: usize,
    ) -> AllocResult<HeapPtr<SparseArrayPropertiesMap>> {
        let old_map = self.0.array_properties().as_sparse();
        let array_length = old_map.array_length();
        let has_non_dense_property = old_map.has_non_dense_property();

        let new_map = SparseArrayPropertiesMap::new_with_array_length(
            cx,
            capacity,
            array_length,
            has_non_dense_property,
        )?;
        self.0.set_array_properties(new_map.cast());

        Ok(new_map)
    }
}

// Only necessary so we get deref for HeapPtrs.
impl IsHeapItem for ArrayProperties {}

impl HeapItem for DenseArrayProperties {
    fn byte_size(dense_array_properties: HeapPtr<Self>) -> usize {
        DenseArrayProperties::calculate_size_in_bytes(dense_array_properties.capacity() as usize)
    }

    fn visit_pointers(mut dense_array_properties: HeapPtr<Self>, visitor: &mut impl HeapVisitor) {
        visitor.visit_pointer(&mut dense_array_properties.shape);

        // SMI and double slots contain no pointers, so only Elements-kind
        // arrays need their slots visited.
        if dense_array_properties.elements_kind() != ElementsKind::Elements {
            return;
        }

        let len = dense_array_properties.len() as usize;
        for slot in &mut dense_array_properties.array.as_mut_slice()[..len] {
            let mut value = Value::from_raw_bits(*slot);
            visitor.visit_value(&mut value);
            *slot = value.as_raw_bits();
        }
    }
}

impl HeapItem for SparseArrayPropertiesMap {
    fn byte_size(map: HeapPtr<Self>) -> usize {
        Self::calculate_size_in_bytes(map.capacity())
    }

    fn visit_pointers(mut map: HeapPtr<Self>, visitor: &mut impl HeapVisitor) {
        map.visit_map_pointers(visitor);

        for (_, property) in map.iter_mut_gc_unsafe() {
            property.visit_pointers(visitor);
        }
    }
}
