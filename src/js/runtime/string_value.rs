use std::{
    cell::Cell,
    cmp::Ordering,
    convert::TryFrom,
    fmt::{self, Write},
    hash::{self},
    mem::{align_of, size_of},
    num::NonZeroU32,
    ptr::copy_nonoverlapping,
};

use crate::{
    common::{
        constants::MAX_STRING_LENGTH,
        string::StringWidth,
        string_iterators::{
            CodePointIterator, CodeUnitIterator, GenericCodePointIterator, GenericCodeUnitIterator,
        },
        unicode::{
            CodePoint, CodeUnit, code_point_from_surrogate_pair, is_ascii,
            is_high_surrogate_code_unit, is_latin1, is_low_surrogate_code_unit, is_newline,
            is_surrogate_code_point, is_whitespace, needs_surrogate_pair,
            try_encode_surrogate_pair,
        },
        wtf_8::{Wtf8CodePointsIterator, Wtf8String},
    },
    must_a,
    runtime::{
        Context, EvalResult, HeapItemKind, Value,
        alloc_error::AllocResult,
        debug_print::{DebugPrint, DebugPrinter},
        error::range_error,
        gc::{Handle, HeapInfo, HeapItem, HeapPtr, HeapVisitor},
        object_value::ObjectValue,
        shape::Shape,
    },
    static_assert,
};

#[derive(PartialEq)]
#[repr(u8)]
enum StringKind {
    /// A string which is the concatenation of a left and right string.
    Concat,
    /// A string where every code unit is represented by a u8. Equivalent to the Latin1 encoding.
    /// Guaranteed to not contain any surrogate code units.
    OneByte,
    /// A string where every code unit is represented by a u16. Equivalent to UTF-16, except that
    /// surrogate code points may appear outside of surrogate pairs.
    ///
    /// May only contain code units representable in a OneByte string.
    TwoByte,
    /// A substring sharing its parent flat string's storage at an
    /// offset. Materialized (flattened) only by operations that need
    /// contiguous storage; accessors below read through the offset.
    Sliced,
}

/// Layout constants for JIT generated code.
pub(crate) const STRING_LEN_OFFSET: usize = std::mem::offset_of!(StringValue, len);
pub(crate) const STRING_KIND_OFFSET: usize = std::mem::offset_of!(StringValue, kind);
pub(crate) const STRING_KIND_CONCAT: u8 = StringKind::Concat as u8;
pub(crate) const STRING_KIND_ONE_BYTE: u8 = StringKind::OneByte as u8;
/// Once a concatenation has been flattened, the left string is the result and the right
/// one is null.
pub(crate) const CONCAT_LEFT_OFFSET: usize = std::mem::offset_of!(ConcatString, left);
pub(crate) const CONCAT_RIGHT_OFFSET: usize = std::mem::offset_of!(ConcatString, right);
pub(crate) const STRING_KIND_TWO_BYTE: u8 = StringKind::TwoByte as u8;
pub(crate) const STRING_KIND_SLICED: u8 = StringKind::Sliced as u8;
pub(crate) const SLICED_OFFSET_OFFSET: usize = std::mem::offset_of!(SlicedString, offset);
pub(crate) const SLICED_PARENT_OFFSET: usize = std::mem::offset_of!(SlicedString, parent);
/// Flatten policy bound: strings up to this length are materialized
/// flat (segmented builder) or flattened on first random access
/// (concat accessor), because the copy is cheaper than repeated
/// rope descent / native fast-path misses. Larger ropes stay lazy
/// and are read through the accessor; sliced strings are O(1)
/// through their parent at any size and never flatten on access.
pub(crate) const SMALL_STRING_FLATTEN_LIMIT: u32 = 1024;
pub(crate) const FLAT_STRING_DATA_OFFSET: usize = FlatString::DATA_OFFSET;
pub(crate) const FLAT_STRING_HASH_OFFSET: usize =
    std::mem::offset_of!(FlatStringNoInteriorMutability, hash_code);

/// Fields common to all strings.
#[repr(C)]
pub struct StringValue {
    shape: HeapPtr<Shape>,
    // Number of code units in the string
    len: u32,
    // Whether this string is a flat string or a concat string
    kind: StringKind,
}

impl StringValue {
    pub fn concat(
        cx: Context,
        left: Handle<StringValue>,
        right: Handle<StringValue>,
    ) -> EvalResult<Handle<StringValue>> {
        // Saturating add to avoid overflow since `check_string_length` will throw if saturated
        let new_len = (left.len() as u64).saturating_add(right.len() as u64);
        let new_len = check_string_length(cx, new_len)?;

        let width = if left.width() == StringWidth::TwoByte || right.width() == StringWidth::TwoByte
        {
            StringWidth::TwoByte
        } else {
            StringWidth::OneByte
        };

        ConcatString::new(cx, left, right, new_len, width)
    }

    /// Segmented builder: join all segments into a single flat
    /// string with one allocation, copying each segment directly
    /// into the result storage. This replaces a left-leaning rope
    /// chain (one concat node per segment, plus a flattening copy
    /// at first content access) for callers that already hold every
    /// segment: replace/replaceAll parts, String.raw, join,
    /// String.prototype.concat. Segment identity is unobservable,
    /// so returning a lone segment (or the empty singleton) matches
    /// concat semantics exactly. Concat/sliced segments are
    /// flattened first (through their handles, so GC movement is
    /// tracked); the result allocation happens after that, and the
    /// copy loop itself allocates nothing, so segment pointers
    /// cannot move while copying.
    pub fn concat_all(
        cx: Context,
        strings: &[Handle<StringValue>],
    ) -> EvalResult<Handle<StringValue>> {
        let mut total: u64 = 0;
        let mut width = StringWidth::OneByte;
        let mut single: Option<Handle<StringValue>> = None;
        let mut count = 0usize;
        for string in strings {
            if string.is_empty() {
                continue;
            }
            count += 1;
            single = Some(*string);
            total = total.saturating_add(u64::from(string.len()));
            if string.width() == StringWidth::TwoByte {
                width = StringWidth::TwoByte;
            }
        }
        let total = check_string_length(cx, total)?;
        match count {
            0 => return Ok(cx.names.empty_string().as_string()),
            1 => return Ok(single.unwrap()),
            _ => {}
        }
        if total > SMALL_STRING_FLATTEN_LIMIT {
            // Flatten policy: eagerly copying a large result only
            // pays when its contents are read; length-only and
            // further-concat uses are cheaper as a rope, and a
            // later flatten copies once either way. (Balanced
            // rope construction was measured slower than the
            // left-leaning fold under copying GC, and every rope
            // walk here is iterative, so depth is not a hazard.)
            let mut result: Option<Handle<StringValue>> = None;
            for string in strings {
                if string.is_empty() {
                    continue;
                }
                result = Some(match result {
                    None => *string,
                    Some(left) => StringValue::concat(cx, left, *string)?,
                });
            }
            return Ok(result.unwrap());
        }
        // Allocate the result first (the only GC point), then
        // copy each segment's pieces directly into it. Rope and
        // sliced segments are read in place, never flattened;
        // segment handles are re-derived after the allocation and
        // nothing allocates while copying.
        let result = FlatString::new_uninit(cx, total, width)?.to_handle();
        let mut index = 0usize;
        for string in strings {
            index = copy_string_pieces_into(result, width, **string, index);
        }
        debug_assert_eq!(index, string_index_to_usize(total));

        Ok(result.as_string())
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn len(&self) -> u32 {
        self.len
    }

    #[inline]
    pub fn is_flat(&self) -> bool {
        matches!(self.kind, StringKind::OneByte | StringKind::TwoByte)
    }

    /// Return the Context for this heap item. Only use when absolutely necessary - prefer to
    /// instead explicitly pass in the Context.
    fn cx(&self) -> Context {
        HeapInfo::from_raw_heap_ptr(self as *const _).cx()
    }
}

impl HeapPtr<StringValue> {
    #[inline]
    pub fn as_flat(&self) -> HeapPtr<FlatString> {
        self.cast()
    }

    /// Return an already flat string, including a flattened concat's forwarding target.
    /// This never allocates or flattens an unprocessed concat.
    #[inline]
    pub fn as_flat_if_available(&self) -> Option<HeapPtr<FlatString>> {
        if self.is_flat() {
            Some(self.as_flat())
        } else if let Some(concat) = self.as_concat_opt() {
            if concat.right.is_none() {
                Some(concat.left.as_flat())
            } else {
                None
            }
        } else {
            let sliced = self.as_sliced();
            if sliced.is_forwarded() {
                Some(sliced.parent)
            } else {
                None
            }
        }
    }

    #[inline]
    pub fn as_concat_opt(&self) -> Option<HeapPtr<ConcatString>> {
        if self.kind == StringKind::Concat {
            Some(self.cast())
        } else {
            None
        }
    }

    /// The contiguous flat storage backing this string as
    /// (parent, start, len) in code units, when it has one
    /// without flattening: flat strings, forwarded concat/sliced
    /// nodes, and live slices (parent storage at an offset).
    /// None for unflattened concat ropes. Callers must not
    /// allocate on the GC heap while holding the parent pointer.
    #[inline]
    pub fn contiguous_range(&self) -> Option<(HeapPtr<FlatString>, u32, u32)> {
        if self.is_flat() {
            Some((self.as_flat(), 0, self.len()))
        } else if let Some(concat) = self.as_concat_opt() {
            if concat.right.is_none() {
                Some((concat.left.as_flat(), 0, self.len()))
            } else {
                None
            }
        } else {
            let sliced = self.as_sliced();
            if sliced.is_forwarded() {
                Some((sliced.parent, 0, self.len()))
            } else {
                Some((sliced.parent, sliced.offset, self.len()))
            }
        }
    }

    #[inline]
    pub fn as_sliced(&self) -> HeapPtr<SlicedString> {
        self.cast()
    }

    #[inline]
    pub fn as_sliced_opt(&self) -> Option<HeapPtr<SlicedString>> {
        if self.kind == StringKind::Sliced {
            Some(self.cast())
        } else {
            None
        }
    }

    #[inline]
    pub fn width(&self) -> StringWidth {
        if let Some(concat_string) = self.as_concat_opt() {
            concat_string.width()
        } else if let Some(sliced) = self.as_sliced_opt() {
            sliced.width
        } else {
            self.as_flat().width()
        }
    }
}

impl DebugPrint for HeapPtr<StringValue> {
    fn debug_format(&self, printer: &mut DebugPrinter) {
        if let Some(concat_string) = self.as_concat_opt() {
            concat_string.debug_format(printer)
        } else if self.as_sliced_opt().is_some() {
            printer.write_default("SlicedString");
        } else {
            self.as_flat().debug_format(printer)
        }
    }
}

impl Handle<StringValue> {
    #[inline]
    pub fn as_concat_opt(&self) -> Option<Handle<ConcatString>> {
        if self.kind == StringKind::Concat {
            Some(self.cast())
        } else {
            None
        }
    }

    #[inline]
    pub fn as_flat(&self) -> Handle<FlatString> {
        self.cast()
    }

    #[inline]
    pub fn as_sliced_opt(&self) -> Option<HeapPtr<SlicedString>> {
        (**self).as_sliced_opt()
    }

    #[inline]
    pub fn as_value(&self) -> Handle<Value> {
        self.cast()
    }

    /// Return the 16-bit code unit at the given index. This may be a surrogate pair that must be
    /// combined with an adjacent code unit to form a full unicode code point.
    ///
    /// Does not bounds check, so only call if index is known to be in range.
    #[inline]
    pub fn code_unit_at(&self, index: u32) -> AllocResult<CodeUnit> {
        if self.is_flat() {
            return Ok((**self).as_flat().code_unit_at(index));
        }
        // Flatten policy: a small concat rope flattens on first
        // random access (leaving forwarding), so repeated access
        // and the JIT native charCodeAt/index fast paths hit flat
        // storage instead of descending the rope or missing on
        // every iteration. Large ropes and sliced strings (O(1)
        // through the parent) read through the accessor without
        // copying.
        self.maybe_flatten_small_concat()?;
        if let Some(code_unit) = string_code_unit_near(**self, index) {
            return Ok(code_unit);
        }
        // A string built piece by piece is as deep as it has pieces.
        Ok(self.flatten()?.code_unit_at(index))
    }

    fn maybe_flatten_small_concat(&self) -> AllocResult<()> {
        if self.len() <= SMALL_STRING_FLATTEN_LIMIT
            && self
                .as_concat_opt()
                .is_some_and(|concat| concat.right.is_some())
        {
            self.flatten()?;
        }
        Ok(())
    }

    /// Return the unicode code point that starts with the code unit at the given index. If pointing
    /// to a surrogate code unit that is not the start of a valid code point then return the value
    /// of that surrogate code unit.
    ///
    /// Does not bounds check, so only call if index is known to be in range.
    #[inline]
    pub fn code_point_at(&self, index: u32) -> AllocResult<CodePoint> {
        if !self.is_flat() {
            self.maybe_flatten_small_concat()?;
            if string_code_unit_near(**self, index).is_none() {
                self.flatten()?;
            }
        }
        // The second half of a surrogate pair may live in the next
        // rope segment, so read both units through the accessor.
        let code_unit = string_code_unit_at(**self, index);
        if is_high_surrogate_code_unit(code_unit) && index + 1 < self.len() {
            let next = string_code_unit_at(**self, index + 1);
            if is_low_surrogate_code_unit(next) {
                return Ok(code_point_from_surrogate_pair(code_unit, next));
            }
        }
        Ok(code_unit as CodePoint)
    }

    /// Return a substring of this string between the given indices. Indices refer to a half-open
    /// range of code units in the string. This function does not bounds check, so caller must make
    /// sure that 0 <= start <= end < string length.
    #[inline]
    pub fn substring(&self, cx: Context, start: u32, end: u32) -> AllocResult<Handle<StringValue>> {
        if start == end {
            return Ok(cx.names.empty_string().as_string());
        }
        if start == 0 && end == self.len() {
            return Ok(*self);
        }
        if self.is_flat() {
            if end - start < SlicedString::MIN_SLICE_LEN {
                return Ok(self.as_flat().substring(cx, start, end)?.as_string());
            }
            return self.as_flat().substring_string(cx, start, end);
        }
        if let Some(sliced) = self.as_sliced_opt()
            && !sliced.is_forwarded()
        {
            // Nested slice: reference the ultimate parent directly
            // so slices never chain.
            let parent = sliced.parent.to_handle();
            return parent.substring_string(cx, sliced.offset + start, sliced.offset + end);
        }
        let flat_string = self.flatten_to_handle()?;
        flat_string.substring_string(cx, start, end)
    }

    /// Return the index of the first occurrence of the search string in this string, starting after
    /// a given index (inclusive). This function does not bounds check the after index, so caller
    /// must be make sure to only pass an after index that is less than or equal to the length of
    /// the string.
    pub fn find(&self, search_string: Handle<StringValue>, after: u32) -> AllocResult<Option<u32>> {
        // Flatten concat ropes first so iteration does not
        // allocate; flat/sliced search strings iterate in place.
        if (*search_string).contiguous_range().is_none() {
            search_string.flatten()?;
        }

        let mut string_code_units = self.iter_slice_code_units(after, self.len())?;
        let mut search_string_code_units = search_string.iter_code_units()?;

        // Find the first character in search string, immediately returning if search string is empty
        let first_search_code_unit = match search_string_code_units.next() {
            None => {
                if after <= self.len() {
                    return Ok(Some(after));
                } else {
                    return Ok(None);
                }
            }
            Some(code_unit) => code_unit,
        };

        let mut current_index = after;

        while let Some(code_unit) = string_code_units.next() {
            // If we see the first code unit in the search string, clone iterators and check all
            // later code units to see if this is a match.
            if code_unit == first_search_code_unit {
                let mut string_code_units = string_code_units.clone();
                let mut search_string_code_units = search_string_code_units.clone();

                loop {
                    match (string_code_units.next(), search_string_code_units.next()) {
                        // If we reach the end of the search string we must have a match
                        (_, None) => return Ok(Some(current_index)),
                        (Some(code_unit_1), Some(code_unit_2)) if code_unit_1 == code_unit_2 => {
                            continue;
                        }
                        _ => break,
                    }
                }
            }

            current_index += 1;
        }

        Ok(None)
    }

    /// Return the index of the last occurrence of the search string in this string, starting before
    /// a given index (inclusive), which may be equal to the length of the string.
    pub fn rfind(
        &self,
        search_string: Handle<StringValue>,
        before: u32,
    ) -> AllocResult<Option<u32>> {
        // Find the end index (exclusive) of the string range to check
        let search_string_len = search_string.len();
        let end_index = u32::min(before + search_string_len, self.len());

        // Search string does not fit before the given index
        if search_string_len > end_index {
            return Ok(None);
        }

        // Flatten concat ropes first so iteration does not
        // allocate; flat/sliced search strings iterate in place.
        if (*search_string).contiguous_range().is_none() {
            search_string.flatten()?;
        }

        let mut string_code_units = self.iter_slice_code_units(0, end_index)?;
        let mut search_string_code_units = search_string.iter_code_units()?;

        // Find the last character in search string, immediately returning if search string is empty
        let last_search_code_unit = match search_string_code_units.next_back() {
            None => return Ok(Some(before)),
            Some(code_unit) => code_unit,
        };

        let mut current_index = end_index - search_string_len;

        while let Some(code_unit) = string_code_units.next_back() {
            // If we see the last code unit in the search string, clone iterators and check all
            // earlier code units to see if this is a match.
            if code_unit == last_search_code_unit {
                let mut string_code_units = string_code_units.clone();
                let mut search_string_code_units = search_string_code_units.clone();

                loop {
                    match (string_code_units.next_back(), search_string_code_units.next_back()) {
                        // If we reach the start of the search string we must have a match
                        (_, None) => return Ok(Some(current_index)),
                        (Some(code_unit_1), Some(code_unit_2)) if code_unit_1 == code_unit_2 => {
                            continue;
                        }
                        _ => break,
                    }
                }
            }

            if current_index == 0 {
                break;
            }

            current_index -= 1;
        }

        Ok(None)
    }

    /// If this string is a concat or sliced string, flatten it into
    /// a single buffer. The node is left as a forwarding pointer to
    /// the flat string, so later flattening is free and every alias
    /// observes the same contents (strings are immutable; only the
    /// representation changes).
    ///
    /// Returns a pointer to the flattened string.
    #[inline]
    pub fn flatten(&self) -> AllocResult<HeapPtr<FlatString>> {
        if let Some(flat) = (**self).as_flat_if_available() {
            return Ok(flat);
        }
        Ok(*self.flatten_to_handle()?)
    }

    /// Flatten as above, returning a handle to the flat string.
    #[inline]
    pub fn flatten_to_handle(&self) -> AllocResult<Handle<FlatString>> {
        if self.is_flat() {
            // Cast the existing handle slot: creating a fresh
            // handle here taxed every substring/flatten caller
            // and accumulated slots in the caller's scope.
            return Ok(self.as_flat());
        }
        if let Some(flat) = (**self).as_flat_if_available() {
            return Ok(flat.to_handle());
        }

        let length = self.len();
        let width = (**self).width();
        // Allocate the result first: this is the only GC point.
        // Afterwards the rope/slice is walked through `self` (a
        // handle, updated by any collection) and copied segment by
        // segment directly into the result storage -- no temporary
        // buffer and no per-code-unit iterator.
        let result = must_a!(FlatString::new_uninit(self.cx(), length, width)).to_handle();
        let index = copy_string_pieces_into(result, width, **self, 0);
        debug_assert_eq!(index, string_index_to_usize(length));

        // Leave a forwarding pointer behind.
        if let Some(mut concat_string) = self.as_concat_opt() {
            concat_string.left = *result.as_string();
            concat_string.right = None;
        } else if let Some(mut sliced) = self.as_sliced_opt() {
            sliced.parent = *result;
            sliced.offset = SlicedString::FORWARDED;
        }

        Ok(result)
    }

    pub fn trim(
        &self,
        cx: Context,
        trim_start: bool,
        trim_end: bool,
    ) -> AllocResult<Handle<StringValue>> {
        // Compute the surviving code-unit range, then substring:
        // the sliced-string policy decides copy vs share, and no
        // temporary buffer is needed either way.
        let mut start = 0u32;
        let mut end = self.len();
        if trim_start {
            for code_point in self.iter_code_points()? {
                if !is_whitespace(code_point) && !is_newline(code_point) {
                    break;
                }
                start += if code_point > 0xFFFF { 2 } else { 1 };
            }
        }
        if trim_end && end > start {
            for code_point in self.iter_code_points()?.rev() {
                if !is_whitespace(code_point) && !is_newline(code_point) {
                    break;
                }
                end -= if code_point > 0xFFFF { 2 } else { 1 };
                if end <= start {
                    break;
                }
            }
        }
        if start >= end {
            return Ok(cx.names.empty_string().as_string());
        }
        self.substring(cx, start, end)
    }

    pub fn repeat(&self, cx: Context, n: u32) -> EvalResult<Handle<FlatString>> {
        let flat_string = self.flatten_to_handle()?;
        let result_len =
            check_string_length(cx, (flat_string.len() as u64).saturating_mul(n as u64))?;
        // Segmented builder: allocate once and fill in place,
        // doubling the filled prefix so large repeats are
        // O(log n) memcpys. The source is behind a handle, so the
        // result allocation may move it safely; nothing allocates
        // while filling.
        let result = FlatString::new_uninit(cx, result_len, flat_string.width())?.to_handle();
        if result_len > 0 {
            match flat_string.width() {
                StringWidth::OneByte => {
                    let dest = unsafe {
                        std::slice::from_raw_parts_mut(
                            result.one_byte_data().cast_mut(),
                            string_index_to_usize(result_len),
                        )
                    };
                    let segment = flat_string.as_one_byte_slice();
                    dest[..segment.len()].copy_from_slice(segment);
                    let mut filled = segment.len();
                    while filled < dest.len() {
                        let take = filled.min(dest.len() - filled);
                        dest.copy_within(..take, filled);
                        filled += take;
                    }
                }
                StringWidth::TwoByte => {
                    let dest = unsafe {
                        std::slice::from_raw_parts_mut(
                            result.two_byte_data().cast_mut(),
                            string_index_to_usize(result_len),
                        )
                    };
                    let segment = flat_string.as_two_byte_slice();
                    dest[..segment.len()].copy_from_slice(segment);
                    let mut filled = segment.len();
                    while filled < dest.len() {
                        let take = filled.min(dest.len() - filled);
                        dest.copy_within(..take, filled);
                        filled += take;
                    }
                }
            }
        }
        Ok(result)
    }

    pub fn substring_equals(
        &self,
        search: Handle<StringValue>,
        start_index: u32,
    ) -> AllocResult<bool> {
        // Piecewise compare through the concat/sliced accessor:
        // neither side is flattened.
        Ok(compare_string_pieces(**self, start_index, *search, 0, Some(search.len()))
            == Ordering::Equal)
    }

    pub fn to_lower_case(self, cx: Context) -> EvalResult<Handle<FlatString>> {
        let flat_string = self.flatten()?;

        match flat_string.width() {
            StringWidth::OneByte => {
                // One byte fast path: allocate the result and
                // convert in place (bitwise), no temporary buffer.
                // The source handle roots it across the allocation.
                let source = self.flatten_to_handle()?;
                let result =
                    FlatString::new_uninit(cx, source.len(), StringWidth::OneByte)?.to_handle();
                let dest = unsafe {
                    std::slice::from_raw_parts_mut(
                        result.one_byte_data().cast_mut(),
                        string_index_to_usize(source.len()),
                    )
                };
                for (dest, &latin1_byte) in dest.iter_mut().zip(source.as_one_byte_slice()) {
                    let set_lowercase = if latin1_byte < 0x80 {
                        latin1_byte.is_ascii_uppercase()
                    } else {
                        // Latin1 lowercase, excluding multiplication sign 0xD7.
                        (b'\xC0'..=b'\xDE').contains(&latin1_byte) && latin1_byte != b'\xD7'
                    };
                    *dest = if set_lowercase {
                        latin1_byte ^ 0x20
                    } else {
                        latin1_byte
                    };
                }
                Ok(result)
            }
            StringWidth::TwoByte => {
                // Two byte slow path - must convert to valid str ranges for to_lowercase function
                let iter = UnsafeCodePointIterator::from_two_byte(flat_string);
                let lowercased = map_valid_substrings(iter, |str| str.to_lowercase());

                Ok(FlatString::from_wtf8(cx, lowercased.as_bytes())?.to_handle())
            }
        }
    }

    pub fn to_upper_case(self, cx: Context) -> EvalResult<Handle<FlatString>> {
        let flat_string = self.flatten()?;

        let code_point_iter = match flat_string.width() {
            StringWidth::OneByte => {
                // Fast path for ASCII-only string, as uppercased Latin1 code points may be out of
                // one byte range or map to multiple code points.
                if flat_string.is_one_byte_ascii() {
                    let source = self.flatten_to_handle()?;
                    let result =
                        FlatString::new_uninit(cx, source.len(), StringWidth::OneByte)?.to_handle();
                    let dest = unsafe {
                        std::slice::from_raw_parts_mut(
                            result.one_byte_data().cast_mut(),
                            string_index_to_usize(source.len()),
                        )
                    };
                    for (dest, &ascii_byte) in dest.iter_mut().zip(source.as_one_byte_slice()) {
                        *dest = if ascii_byte.is_ascii_lowercase() {
                            ascii_byte ^ 0x20
                        } else {
                            ascii_byte
                        };
                    }
                    return Ok(result);
                }

                UnsafeCodePointIterator::from_one_byte(flat_string)
            }
            StringWidth::TwoByte => UnsafeCodePointIterator::from_two_byte(flat_string),
        };

        // Slow path - must convert to valid str ranges for to_uppercase function
        let uppercased = map_valid_substrings(code_point_iter, |str| str.to_uppercase());

        Ok(FlatString::from_wtf8(cx, uppercased.as_bytes())?.to_handle())
    }

    pub fn to_wtf8_string(self) -> EvalResult<Wtf8String> {
        let flat_string = self.flatten()?;
        Ok(flat_string.to_wtf8_string())
    }

    pub fn is_well_formed(&self) -> AllocResult<bool> {
        let flat_string = self.flatten()?;
        Ok(flat_string.is_well_formed())
    }

    pub fn to_well_formed(self, cx: Context) -> EvalResult<HeapPtr<FlatString>> {
        let flat_string = self.flatten()?;
        flat_string.to_well_formed(cx)
    }

    /// Return an iterator over the code units of this string between the provided start and end
    /// indices (start index is inclusive, end index is exclusive).
    pub fn iter_slice_code_units(
        &self,
        start: u32,
        end: u32,
    ) -> AllocResult<UnsafeCodeUnitIterator> {
        // Sliced strings iterate over the parent storage in
        // place instead of flattening (copying) the remainder.
        let (flat_string, offset, _) = match (**self).contiguous_range() {
            Some(range) => range,
            None => (self.flatten()?, 0, self.len()),
        };

        match flat_string.width() {
            StringWidth::OneByte => Ok(UnsafeCodeUnitIterator::from_one_byte_slice(
                flat_string,
                offset + start,
                offset + end,
            )),
            StringWidth::TwoByte => Ok(UnsafeCodeUnitIterator::from_two_byte_slice(
                flat_string,
                offset + start,
                offset + end,
            )),
        }
    }

    /// Return an iterator over the code points of this string between the provided start and end
    /// indices (start index is inclusive, end index is exclusive).
    pub fn iter_slice_code_points(
        &self,
        start: u32,
        end: u32,
    ) -> AllocResult<UnsafeCodePointIterator> {
        let (flat_string, offset, _) = match (**self).contiguous_range() {
            Some(range) => range,
            None => (self.flatten()?, 0, self.len()),
        };

        match flat_string.width() {
            StringWidth::OneByte => Ok(UnsafeCodePointIterator::from_one_byte_slice(
                flat_string,
                offset + start,
                offset + end,
            )),
            StringWidth::TwoByte => Ok(UnsafeCodePointIterator::from_two_byte_slice(
                flat_string,
                offset + start,
                offset + end,
            )),
        }
    }

    pub fn iter_code_units(&self) -> AllocResult<UnsafeCodeUnitIterator> {
        self.iter_slice_code_units(0, self.len())
    }

    pub fn iter_code_points(&self) -> AllocResult<UnsafeCodePointIterator> {
        self.iter_slice_code_points(0, self.len())
    }

    pub fn equals(&self, other: &Self) -> AllocResult<bool> {
        if self.len() != other.len() {
            return Ok(false);
        }
        // Piecewise compare: ropes and slices are read in place
        // instead of being flattened for one comparison.
        Ok(string_values_equal(**self, **other))
    }

    pub fn compare(&self, other: &Self) -> AllocResult<Ordering> {
        if (**self).ptr_eq(&**other) {
            return Ok(Ordering::Equal);
        }
        Ok(compare_string_pieces(**self, 0, **other, 0, None))
    }
}

/// Checks if the string length is within the allowed maximum length and returns length if so.
///
/// Otherwise returns a RangeError.
fn check_string_length(cx: Context, length: u64) -> EvalResult<u32> {
    if length > MAX_STRING_LENGTH as u64 {
        return string_exceeds_max_length_error(cx);
    }

    Ok(length as u32)
}

pub fn string_exceeds_max_length_error<T>(cx: Context) -> EvalResult<T> {
    range_error(cx, "String exceeds maximum length")
}

impl From<Handle<StringValue>> for Handle<ObjectValue> {
    fn from(value: Handle<StringValue>) -> Self {
        value.cast()
    }
}

impl fmt::Display for Handle<FlatString> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

fn format_code_point_iter(
    f: &mut fmt::Formatter,
    iter: impl Iterator<Item = CodePoint>,
) -> fmt::Result {
    for code_point in iter {
        let char = char::from_u32(code_point).unwrap_or(char::REPLACEMENT_CHARACTER);
        f.write_char(char)?;
    }

    Ok(())
}

impl Handle<StringValue> {
    pub fn format(&self) -> AllocResult<String> {
        let flat_string = self.flatten()?;
        Ok(flat_string.to_string())
    }
}

impl fmt::Display for HeapPtr<FlatString> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        format_code_point_iter(f, self.iter_code_points())
    }
}

#[repr(C)]
pub struct FlatString {
    // Fields inherited from StringValue
    shape: HeapPtr<Shape>,
    len: u32,
    kind: StringKind,
    // Whether this is the canonical interned string for its code unit sequence
    is_interned: bool,
    // Cached hash code for this string's value, computed lazily
    hash_code: Cell<Option<NonZeroU32>>,
    // Start of the string's array of code points. Variable sized but array has a single item
    // for alignment.
    data: [u8; 1],
}

// FlatString with no interior mutability. Keep in sync with FlatString. Needed to inspect layout
// of FlatString in const context.
//
// Can remove once https://github.com/rust-lang/rust/issues/69908 is resolved.
#[repr(C)]
struct FlatStringNoInteriorMutability {
    shape: HeapPtr<Shape>,
    len: u32,
    kind: StringKind,
    is_interned: bool,
    hash_code: Option<NonZeroU32>,
    data: [u8; 1],
}

impl FlatString {
    pub(crate) const DATA_OFFSET: usize =
        std::mem::offset_of!(FlatStringNoInteriorMutability, data);

    fn new_one_byte(cx: Context, one_byte_slice: &[u8]) -> EvalResult<HeapPtr<FlatString>> {
        let len = check_string_length(cx, one_byte_slice.len() as u64)?;
        let string = Self::new_uninit(cx, len, StringWidth::OneByte)?;

        unsafe {
            copy_nonoverlapping(
                one_byte_slice.as_ptr(),
                string.one_byte_data().cast_mut(),
                string_index_to_usize(len),
            );
        }

        Ok(string)
    }

    fn new_two_byte(cx: Context, two_byte_slice: &[u16]) -> EvalResult<HeapPtr<FlatString>> {
        let len = check_string_length(cx, two_byte_slice.len() as u64)?;
        let string = Self::new_uninit(cx, len, StringWidth::TwoByte)?;

        unsafe {
            copy_nonoverlapping(
                two_byte_slice.as_ptr(),
                string.two_byte_data().cast_mut(),
                string_index_to_usize(len),
            );
        }

        Ok(string)
    }

    fn new_uninit(cx: Context, len: u32, width: StringWidth) -> EvalResult<HeapPtr<FlatString>> {
        let kind = match width {
            StringWidth::OneByte => StringKind::OneByte,
            StringWidth::TwoByte => StringKind::TwoByte,
        };

        let size = Self::calculate_size_in_bytes(len, width);
        let mut string = cx.alloc_uninit_with_size::<FlatString>(size)?;

        string.shape = cx.shapes.get(HeapItemKind::StringValue);
        string.len = len;
        string.kind = kind;
        string.is_interned = false;
        string.hash_code = Cell::new(None);

        Ok(string)
    }

    /// Segmented builder: allocate a flat string of `len` code
    /// units and fill its storage in place. The fill closure runs
    /// after the allocation (the only GC point) and must not
    /// allocate on the GC heap or run JS -- the result would move
    /// under the destination slice. It may read any rooted
    /// (handle-held) source strings, re-deriving their slices
    /// inside the closure. This replaces build-a-Vec-then-copy
    /// for join/replace-style segment assembly.
    pub(crate) fn build_one_byte(
        cx: Context,
        len: u32,
        fill: impl FnOnce(&mut [u8]),
    ) -> EvalResult<Handle<FlatString>> {
        let result = Self::new_uninit(cx, len, StringWidth::OneByte)?.to_handle();
        let dest = unsafe {
            std::slice::from_raw_parts_mut(
                result.one_byte_data().cast_mut(),
                string_index_to_usize(len),
            )
        };
        fill(dest);
        Ok(result)
    }

    pub(crate) fn build_two_byte(
        cx: Context,
        len: u32,
        fill: impl FnOnce(&mut [u16]),
    ) -> EvalResult<Handle<FlatString>> {
        let result = Self::new_uninit(cx, len, StringWidth::TwoByte)?.to_handle();
        let dest = unsafe {
            std::slice::from_raw_parts_mut(
                result.two_byte_data().cast_mut(),
                string_index_to_usize(len),
            )
        };
        fill(dest);
        Ok(result)
    }

    pub fn from_wtf8(cx: Context, bytes: &[u8]) -> EvalResult<HeapPtr<FlatString>> {
        // Scan string to find total number of code units and see if a two-byte string must be used
        let mut has_two_byte_chars = false;
        let mut has_non_ascii_one_byte_chars = false;
        let mut length: usize = 0;

        for code_point in Wtf8CodePointsIterator::new(bytes) {
            if !is_ascii(code_point) {
                if !is_latin1(code_point) {
                    has_two_byte_chars = true;

                    // Two code units are needed if this is a surrogate pair
                    if needs_surrogate_pair(code_point) {
                        length += 2;
                    } else {
                        length += 1;
                    }
                } else {
                    has_non_ascii_one_byte_chars = true;
                    length += 1;
                }
            } else {
                length += 1;
            }
        }

        if has_two_byte_chars {
            // Two byte strings are copied into buffer one character at a time, checking if character
            // must be encoded as a surrogate pair.
            let mut buf: Vec<u16> = Vec::with_capacity(length);
            let uninit_buf = buf.spare_capacity_mut();

            let mut index = 0;
            for code_point in Wtf8CodePointsIterator::new(bytes) {
                match try_encode_surrogate_pair(code_point) {
                    None => {
                        uninit_buf[index].write(code_point as u16);
                        index += 1;
                    }
                    Some((high, low)) => {
                        uninit_buf[index].write(high);
                        uninit_buf[index + 1].write(low);
                        index += 2;
                    }
                }
            }

            unsafe { buf.set_len(length) };

            FlatString::new_two_byte(cx, &buf)
        } else if !has_non_ascii_one_byte_chars {
            // If this string is pure ASCII then we can directly copy the UTF-8 string.
            FlatString::new_one_byte(cx, bytes)
        } else {
            // Otherwise we must copy each character into a new buffer, converting from UTF-8 to Latin1
            let mut buf: Vec<u8> = Vec::with_capacity(length);
            let uninit_buf = buf.spare_capacity_mut();

            // Copy each character into the buffer
            for (index, code_point) in Wtf8CodePointsIterator::new(bytes).enumerate() {
                uninit_buf[index].write(code_point as u8);
            }

            unsafe { buf.set_len(length) };

            FlatString::new_one_byte(cx, &buf)
        }
    }

    /// Create a new one byte string from a slice of Latin1 bytes
    pub fn from_one_byte_slice(
        cx: Context,
        one_byte_slice: &[u8],
    ) -> EvalResult<HeapPtr<FlatString>> {
        FlatString::new_one_byte(cx, one_byte_slice)
    }

    pub fn from_code_unit(cx: Context, code_unit: CodeUnit) -> AllocResult<Handle<FlatString>> {
        // Safe since string length will never exceed limit
        Ok(must_a!(Self::from_code_points(cx, &[code_unit as CodePoint])))
    }

    pub fn from_code_point(cx: Context, code_point: CodePoint) -> AllocResult<Handle<FlatString>> {
        // Safe since string length will never exceed limit
        Ok(must_a!(Self::from_code_points(cx, &[code_point])))
    }

    #[inline]
    pub fn from_code_points(
        cx: Context,
        code_points: &[CodePoint],
    ) -> EvalResult<Handle<FlatString>> {
        let is_one_byte = code_points.iter().all(|code_point| is_latin1(*code_point));

        if is_one_byte {
            let one_byte_buf = code_points
                .iter()
                .map(|code_point| *code_point as u8)
                .collect::<Vec<_>>();
            Ok(FlatString::new_one_byte(cx, &one_byte_buf)?.to_handle())
        } else {
            let mut two_byte_buf = vec![];
            for code_point in code_points {
                match try_encode_surrogate_pair(*code_point) {
                    None => two_byte_buf.push(*code_point as CodeUnit),
                    Some((high, low)) => {
                        two_byte_buf.push(high);
                        two_byte_buf.push(low);
                    }
                }
            }

            Ok(FlatString::new_two_byte(cx, &two_byte_buf)?.to_handle())
        }
    }

    #[inline]
    fn calculate_size_in_bytes(length: u32, width: StringWidth) -> usize {
        match width {
            StringWidth::OneByte => {
                Self::DATA_OFFSET + string_index_to_usize(length) * size_of::<u8>()
            }
            StringWidth::TwoByte => {
                Self::DATA_OFFSET + string_index_to_usize(length) * size_of::<u16>()
            }
        }
    }

    #[inline]
    pub fn len(&self) -> u32 {
        self.len
    }

    #[inline]
    pub fn width(&self) -> StringWidth {
        if self.kind == StringKind::OneByte {
            StringWidth::OneByte
        } else {
            StringWidth::TwoByte
        }
    }

    pub fn is_interned(&self) -> bool {
        self.is_interned
    }

    pub fn intern(&mut self) {
        self.is_interned = true
    }

    #[inline]
    pub const fn shape(&self) -> HeapPtr<Shape> {
        self.shape
    }

    #[inline]
    pub const fn one_byte_data(&self) -> *const u8 {
        self.data.as_ptr()
    }

    #[inline]
    pub const fn two_byte_data(&self) -> *const u16 {
        self.data.as_ptr() as *const u16
    }

    #[inline]
    pub const fn as_one_byte_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.one_byte_data(), string_index_to_usize(self.len)) }
    }

    #[inline]
    pub const fn as_two_byte_slice(&self) -> &[u16] {
        unsafe { std::slice::from_raw_parts(self.two_byte_data(), string_index_to_usize(self.len)) }
    }

    #[inline]
    pub const fn one_byte_code_unit_at(&self, index: u32) -> u8 {
        self.as_one_byte_slice()[string_index_to_usize(index)]
    }

    #[inline]
    pub const fn two_byte_code_unit_at(&self, index: u32) -> u16 {
        self.as_two_byte_slice()[string_index_to_usize(index)]
    }

    /// Whether this is a one byte string containing all ASCII characters
    fn is_one_byte_ascii(&self) -> bool {
        // TODO: Optimize by checking multiple bytes at a time using multi-byte mask
        for byte in self.as_one_byte_slice() {
            if *byte >= 0x80 {
                return false;
            }
        }

        true
    }

    #[inline]
    pub fn code_unit_at(&self, index: u32) -> CodeUnit {
        match self.width() {
            StringWidth::OneByte => self.one_byte_code_unit_at(index) as CodeUnit,
            StringWidth::TwoByte => self.two_byte_code_unit_at(index),
        }
    }
}

/// Deterministic string hash code, cached on the flat string.
///
/// Replaces SipHash13 (via `DefaultHasher`) fed one code unit at a time,
/// which cost a full SipHash compression even for a two-character key --
/// paid by every fresh string used as a Map/Set/property key. This is a
/// wyhash-style multiply-fold (`mum`) mix over code units packed four to a
/// `u64` in little-endian `u16` lanes: a short string is a single 128-bit
/// multiply-fold, longer strings one per four code units. Packing by code
/// unit (not by storage byte) makes one-byte and two-byte spellings of the
/// same string hash identically, as equality requires; the length is mixed
/// in so trailing zero code units cannot alias a shorter string.
///
/// The hash code is intentionally *not* seeded: it is cached in the heap
/// object and must agree between equal strings created at different times
/// (and between the serialized initial heap and runtime strings, which are
/// built by the same code). Hash-flooding resistance for Map/Set does not
/// rely on this value being secret -- the table hash re-mixes it with a
/// per-map secret seed (see `collections::hasher::SeededHasher`). What this
/// hash must provide is avalanche quality (so all 32 bits are usable) and
/// resistance to cheap algebraic multicollisions, which the multiply-fold
/// mix gives and a polynomial/FNV-style hash would not.
fn compute_hash_code(string: HeapPtr<FlatString>) -> NonZeroU32 {
    match string.width() {
        StringWidth::OneByte => {
            compute_hash_code_slice(string.len(), Some(string.as_one_byte_slice()), None)
        }
        StringWidth::TwoByte => {
            compute_hash_code_slice(string.len(), None, Some(string.as_two_byte_slice()))
        }
    }
}

/// Hash code over a code-unit slice (a whole flat string or a
/// sliced string's range of its parent). Identical algorithm and
/// packing either way, so representation never affects the hash.
fn compute_hash_code_slice(
    len: u32,
    one_byte: Option<&[u8]>,
    two_byte: Option<&[u16]>,
) -> NonZeroU32 {
    #[inline]
    fn mum_mix(a: u64, b: u64) -> u64 {
        let product = (a as u128).wrapping_mul(b as u128);
        (product as u64) ^ ((product >> 64) as u64)
    }

    const SEED: u64 = 0xa076_1d64_78bd_642f;
    const MIX_1: u64 = 0xe703_7ed1_a0b4_28db;
    const MIX_2: u64 = 0x8ebc_6af0_9c88_c6e3;

    let len = u64::from(len);
    let mut hash = SEED ^ len;

    match (one_byte, two_byte) {
        (Some(bytes), None) => {
            let (chunks, remainder) = bytes.as_chunks::<4>();
            for chunk in chunks {
                let packed = chunk[0] as u64
                    | (chunk[1] as u64) << 16
                    | (chunk[2] as u64) << 32
                    | (chunk[3] as u64) << 48;
                hash = mum_mix(hash ^ MIX_1, packed ^ MIX_2);
            }
            if !remainder.is_empty() {
                let mut packed = 0u64;
                for (i, &byte) in remainder.iter().enumerate() {
                    packed |= (byte as u64) << (16 * i);
                }
                hash = mum_mix(hash ^ MIX_1, packed ^ MIX_2);
            }
        }
        (None, Some(units)) => {
            let (chunks, remainder) = units.as_chunks::<4>();
            for chunk in chunks {
                let packed = chunk[0] as u64
                    | (chunk[1] as u64) << 16
                    | (chunk[2] as u64) << 32
                    | (chunk[3] as u64) << 48;
                hash = mum_mix(hash ^ MIX_1, packed ^ MIX_2);
            }
            if !remainder.is_empty() {
                let mut packed = 0u64;
                for (i, &unit) in remainder.iter().enumerate() {
                    packed |= (unit as u64) << (16 * i);
                }
                hash = mum_mix(hash ^ MIX_1, packed ^ MIX_2);
            }
        }
        _ => unreachable!("exactly one slice form"),
    }

    // Final avalanche so the truncated low 32 bits are as strong as the
    // high bits. The empty string skips the loop and still mixes here.
    hash = mum_mix(hash ^ MIX_2, len ^ MIX_1);

    // Truncate hash code, making sure it is nonzero
    let hash_code = (hash ^ (hash >> 32)) as u32;
    NonZeroU32::try_from(hash_code).unwrap_or(NonZeroU32::new(1).unwrap())
}

impl HeapPtr<FlatString> {
    #[inline]
    pub fn as_string(&self) -> HeapPtr<StringValue> {
        self.cast()
    }

    pub fn hash_code(&self) -> NonZeroU32 {
        match self.hash_code.get() {
            Some(hash_code) => hash_code,
            // Lazily compute and cache hash code
            None => {
                let hash_code = compute_hash_code(*self);
                self.hash_code.set(Some(hash_code));
                hash_code
            }
        }
    }

    pub fn to_wtf8_string(self) -> Wtf8String {
        let mut wtf8_string = Wtf8String::new();
        for code_point in self.iter_code_points() {
            wtf8_string.push(code_point);
        }

        wtf8_string
    }

    pub fn is_well_formed(&self) -> bool {
        match self.width() {
            // One byte strings are always well-formed
            StringWidth::OneByte => true,
            // Two byte strings are well-formed if they do not contain any unpaired surrogates
            StringWidth::TwoByte => {
                for code_point in self.iter_code_points() {
                    if is_surrogate_code_point(code_point) {
                        return false;
                    }
                }

                true
            }
        }
    }

    pub fn to_well_formed(self, cx: Context) -> EvalResult<HeapPtr<FlatString>> {
        match self.width() {
            // One byte strings are always well-formed so never allocate new string
            StringWidth::OneByte => Ok(self),
            // Two byte strings are well-formed if they do not contain any unpaired surrogates
            StringWidth::TwoByte => {
                if self.is_well_formed() {
                    return Ok(self);
                }

                // Copy all code points to new string, replacing unpaired surrogates with the
                // replacement character.
                let mut wtf8_string = Wtf8String::new();

                for code_point in self.iter_code_points() {
                    if is_surrogate_code_point(code_point) {
                        wtf8_string.push_char(char::REPLACEMENT_CHARACTER);
                    } else {
                        wtf8_string.push(code_point);
                    }
                }

                FlatString::from_wtf8(cx, wtf8_string.as_bytes())
            }
        }
    }

    pub fn iter_code_units(&self) -> UnsafeCodeUnitIterator {
        match self.width() {
            StringWidth::OneByte => UnsafeCodeUnitIterator::from_one_byte(*self),
            StringWidth::TwoByte => UnsafeCodeUnitIterator::from_two_byte(*self),
        }
    }

    pub fn iter_code_points(&self) -> UnsafeCodePointIterator {
        match self.width() {
            StringWidth::OneByte => UnsafeCodePointIterator::from_one_byte(*self),
            StringWidth::TwoByte => UnsafeCodePointIterator::from_two_byte(*self),
        }
    }
}

impl DebugPrint for HeapPtr<FlatString> {
    fn debug_format(&self, printer: &mut DebugPrinter) {
        printer.write_default_with_context("String", &self.to_string());
    }
}

impl Handle<FlatString> {
    #[inline]
    pub fn as_string(&self) -> Handle<StringValue> {
        self.cast()
    }

    #[inline]
    pub fn as_value(&self) -> Handle<Value> {
        self.cast()
    }

    pub fn iter_code_points_safe(&self) -> SafeCodePointIterator {
        SafeCodePointIterator::from_string(*self)
    }

    /// Return a substring of this string between two code unit indices as a new FlatString.
    #[inline]
    pub fn substring(&self, cx: Context, start: u32, end: u32) -> AllocResult<Handle<FlatString>> {
        let start = string_index_to_usize(start);
        let end = string_index_to_usize(end);
        let len = (end - start) as u32;

        if self.len() == len {
            return Ok(*self);
        }

        // String length is guaranteed to be in range as it is a substring of an existing string
        let substring = must_a!(FlatString::new_uninit(cx, len, self.width()));

        unsafe {
            match self.width() {
                StringWidth::OneByte => copy_nonoverlapping(
                    self.as_one_byte_slice()[start..end].as_ptr(),
                    substring.one_byte_data().cast_mut(),
                    end - start,
                ),
                StringWidth::TwoByte => copy_nonoverlapping(
                    self.as_two_byte_slice()[start..end].as_ptr(),
                    substring.two_byte_data().cast_mut(),
                    end - start,
                ),
            }
        }

        Ok(substring.to_handle())
    }

    /// Substring as a general string value, applying the
    /// sliced-string policy: share the parent's storage when the
    /// substring is at least `MIN_SLICE_LEN` code units and at
    /// least a quarter of the parent (bounded pinning), otherwise
    /// copy flat. Identity is unobservable either way.
    #[inline]
    pub fn substring_string(
        &self,
        cx: Context,
        start: u32,
        end: u32,
    ) -> AllocResult<Handle<StringValue>> {
        let len = end - start;
        if len == 0 {
            return Ok(cx.names.empty_string().as_string());
        }
        if len == self.len() {
            return Ok(self.as_string());
        }
        if len >= SlicedString::MIN_SLICE_LEN && u64::from(len) * 4 >= u64::from(self.len()) {
            return SlicedString::new(cx, *self, start, len);
        }
        Ok(self.substring(cx, start, end)?.as_string())
    }

    /// Return a substring of this string between two *byte* indices as a new FlatString.
    #[inline]
    pub fn substring_by_byte_index(
        &self,
        cx: Context,
        start: usize,
        end: usize,
    ) -> AllocResult<Handle<FlatString>> {
        match self.width() {
            StringWidth::OneByte => self.substring(cx, start as u32, end as u32),
            StringWidth::TwoByte => self.substring(cx, (start / 2) as u32, (end / 2) as u32),
        }
    }
}

impl PartialEq for HeapPtr<FlatString> {
    fn eq(&self, other: &Self) -> bool {
        // Fast path if lengths differ
        if self.len != other.len {
            return false;
        }

        // Same-width slice compare (memcmp); mixed widths fall
        // back to code-unit iteration.
        match (self.width(), other.width()) {
            (StringWidth::OneByte, StringWidth::OneByte) => {
                self.as_one_byte_slice() == other.as_one_byte_slice()
            }
            (StringWidth::TwoByte, StringWidth::TwoByte) => {
                self.as_two_byte_slice() == other.as_two_byte_slice()
            }
            _ => {
                let mut iter1 = self.iter_code_units();
                let mut iter2 = other.iter_code_units();
                iter1.consume_equals(&mut iter2)
            }
        }
    }
}

impl PartialEq for Handle<FlatString> {
    fn eq(&self, other: &Self) -> bool {
        (**self).eq(&**other)
    }
}

impl HeapPtr<FlatString> {
    /// Compare a flat string against a Rust `&str`.
    pub fn eq_str(&self, other: &str) -> bool {
        let mut iter1 = self.iter_code_points();
        let mut iter2 = other.chars();

        loop {
            match (iter1.next(), iter2.next()) {
                (None, None) => return true,
                (None, Some(_)) | (Some(_), None) => return false,
                (Some(code_point_1), Some(code_point_2)) => {
                    if code_point_1 != code_point_2 as CodePoint {
                        return false;
                    }
                }
            }
        }
    }
}

impl Eq for HeapPtr<FlatString> {}

impl Eq for Handle<FlatString> {}

impl hash::Hash for HeapPtr<FlatString> {
    fn hash<H: hash::Hasher>(&self, state: &mut H) {
        self.hash_code().hash(state)
    }
}

impl hash::Hash for Handle<FlatString> {
    fn hash<H: hash::Hasher>(&self, state: &mut H) {
        (**self).hash(state)
    }
}

impl PartialOrd for HeapPtr<FlatString> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialOrd for Handle<FlatString> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for HeapPtr<FlatString> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // Same-width slice order is code-unit order.
        match (self.width(), other.width()) {
            (StringWidth::OneByte, StringWidth::OneByte) => {
                return self.as_one_byte_slice().cmp(other.as_one_byte_slice());
            }
            (StringWidth::TwoByte, StringWidth::TwoByte) => {
                return self.as_two_byte_slice().cmp(other.as_two_byte_slice());
            }
            _ => {}
        }
        let mut iter1 = self.iter_code_units();
        let mut iter2 = other.iter_code_units();

        loop {
            match (iter1.next(), iter2.next()) {
                (None, None) => return Ordering::Equal,
                (None, Some(_)) => return Ordering::Less,
                (Some(_), None) => return Ordering::Greater,
                (Some(code_unit_1), Some(code_unit_2)) => {
                    if code_unit_1 < code_unit_2 {
                        return Ordering::Less;
                    } else if code_unit_1 > code_unit_2 {
                        return Ordering::Greater;
                    }
                }
            }
        }
    }
}

impl Ord for Handle<FlatString> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (**self).cmp(&**other)
    }
}

#[inline]
pub const fn string_index_to_usize(index: u32) -> usize {
    index as usize
}

/// A string which is the concatenation of a left and right string. Will be lazily flattened when
/// an indexing operation is performed. Tracks the total string length, and the widest width seen
/// in the entire concat tree.
///
/// When a string is flattened the left side points to the new flat string, while the right is None.
#[repr(C)]
pub struct ConcatString {
    // Fields inherited from StringValue
    shape: HeapPtr<Shape>,
    len: u32,
    kind: StringKind,
    // Width of this concat string
    width: StringWidth,
    left: HeapPtr<StringValue>,
    right: Option<HeapPtr<StringValue>>,
}

impl ConcatString {
    fn new(
        cx: Context,
        left: Handle<StringValue>,
        right: Handle<StringValue>,
        len: u32,
        width: StringWidth,
    ) -> EvalResult<Handle<StringValue>> {
        let mut string = cx.alloc_uninit::<ConcatString>()?;

        string.shape = cx.shapes.get(HeapItemKind::StringValue);
        string.len = len;
        string.kind = StringKind::Concat;
        string.width = width;
        string.left = *left;
        string.right = Some(*right);

        Ok(string.as_string().to_handle())
    }

    fn width(&self) -> StringWidth {
        self.width
    }

    /// Left segment of the concat tree. If the string has been flattened this is the flat
    /// string holding the entire contents and `right` is None.
    #[inline]
    pub fn left(&self) -> HeapPtr<StringValue> {
        self.left
    }

    #[inline]
    pub fn right(&self) -> Option<HeapPtr<StringValue>> {
        self.right
    }
}

impl HeapPtr<ConcatString> {
    #[inline]
    pub fn as_string(&self) -> HeapPtr<StringValue> {
        self.cast()
    }
}

impl DebugPrint for HeapPtr<ConcatString> {
    fn debug_format(&self, printer: &mut DebugPrinter) {
        printer.write_default("ConcatString");
    }
}

/// A substring sharing its parent flat string's storage. Created
/// only by the substring policy in `substring_string`: long enough
/// that copying costs more than the node, and at least a quarter
/// of the parent so a small slice cannot pin a huge parent (and
/// copying-GC cannot be taxed for the parent's full size on behalf
/// of a tiny live slice). Short or relatively tiny substrings are
/// copied flat, as before.
///
/// When flattened, `parent` points at the materialized flat string
/// and `offset` is `FORWARDED`, mirroring concat forwarding.
#[repr(C)]
pub struct SlicedString {
    // Fields inherited from StringValue
    shape: HeapPtr<Shape>,
    len: u32,
    kind: StringKind,
    width: StringWidth,
    offset: u32,
    hash_code: Cell<Option<NonZeroU32>>,
    parent: HeapPtr<FlatString>,
}

impl SlicedString {
    pub(crate) const FORWARDED: u32 = u32::MAX;
    /// Minimum substring length worth sharing storage for.
    pub(crate) const MIN_SLICE_LEN: u32 = 16;

    fn new(
        cx: Context,
        parent: Handle<FlatString>,
        offset: u32,
        len: u32,
    ) -> AllocResult<Handle<StringValue>> {
        let mut string = cx.alloc_uninit::<SlicedString>()?;
        string.shape = cx.shapes.get(HeapItemKind::StringValue);
        string.len = len;
        string.kind = StringKind::Sliced;
        string.width = parent.width();
        string.offset = offset;
        string.hash_code = Cell::new(None);
        string.parent = *parent;
        Ok(string.as_string().to_handle())
    }

    #[inline]
    pub fn is_forwarded(&self) -> bool {
        self.offset == Self::FORWARDED
    }

    /// The flat string whose storage this slice shares.
    #[inline]
    pub fn parent(&self) -> HeapPtr<FlatString> {
        self.parent
    }

    /// Start of this slice in its parent. Only meaningful if not forwarded.
    #[inline]
    pub fn offset(&self) -> u32 {
        self.offset
    }
}

impl HeapPtr<SlicedString> {
    #[inline]
    pub fn as_string(&self) -> HeapPtr<StringValue> {
        self.cast()
    }

    /// Content hash without flattening, cached on the node. Equal
    /// strings hash equally regardless of representation because
    /// the hash is over code units (see `compute_hash_code`).
    pub fn hash_code(&self) -> NonZeroU32 {
        if let Some(hash_code) = self.hash_code.get() {
            return hash_code;
        }
        let hash_code = if self.is_forwarded() {
            self.parent.hash_code()
        } else {
            let start = string_index_to_usize(self.offset);
            let end = start + string_index_to_usize(self.len);
            match self.width {
                StringWidth::OneByte => compute_hash_code_slice(
                    self.len,
                    Some(&self.parent.as_one_byte_slice()[start..end]),
                    None,
                ),
                StringWidth::TwoByte => compute_hash_code_slice(
                    self.len,
                    None,
                    Some(&self.parent.as_two_byte_slice()[start..end]),
                ),
            }
        };
        self.hash_code.set(Some(hash_code));
        hash_code
    }
}

/// One contiguous piece of a string: (flat string, start, len) in
/// code units. Concat trees and slices decompose into pieces
/// without allocating on the GC heap or flattening; the caller
/// must not allocate on the GC heap while holding pieces (the
/// flat pointers would move), which the accessor operations
/// below never do.
pub(crate) type StringPiece = (HeapPtr<FlatString>, u32, u32);

/// Copy every piece of `string` into `result` at code-unit
/// `index`, widening one-byte pieces into a two-byte result.
/// Returns the next index. Allocates nothing on the GC heap;
/// `result` is handle-rooted and `string` must be re-derived
/// from a handle by the caller after any allocation.
pub(crate) fn copy_string_pieces_into(
    result: Handle<FlatString>,
    width: StringWidth,
    string: HeapPtr<StringValue>,
    mut index: usize,
) -> usize {
    if let Some(flat) = string.as_flat_if_available() {
        let piece_len = string_index_to_usize(string.len());
        match width {
            StringWidth::OneByte => {
                let dest = unsafe {
                    std::slice::from_raw_parts_mut(
                        result.one_byte_data().cast_mut().add(index),
                        piece_len,
                    )
                };
                dest.copy_from_slice(flat.as_one_byte_slice());
            }
            StringWidth::TwoByte => {
                let dest = unsafe {
                    std::slice::from_raw_parts_mut(
                        result.two_byte_data().cast_mut().add(index),
                        piece_len,
                    )
                };
                match flat.width() {
                    StringWidth::OneByte => {
                        for (dest, &byte) in dest.iter_mut().zip(flat.as_one_byte_slice()) {
                            *dest = u16::from(byte);
                        }
                    }
                    StringWidth::TwoByte => {
                        dest.copy_from_slice(flat.as_two_byte_slice());
                    }
                }
            }
        }
        return index + piece_len;
    }
    for (flat, start, piece_len) in StringPieces::new(string) {
        let start = string_index_to_usize(start);
        let piece_len = string_index_to_usize(piece_len);
        match width {
            StringWidth::OneByte => {
                debug_assert!(flat.width() == StringWidth::OneByte);
                let segment = &flat.as_one_byte_slice()[start..start + piece_len];
                let dest = unsafe {
                    std::slice::from_raw_parts_mut(
                        result.one_byte_data().cast_mut().add(index),
                        piece_len,
                    )
                };
                dest.copy_from_slice(segment);
            }
            StringWidth::TwoByte => {
                let dest = unsafe {
                    std::slice::from_raw_parts_mut(
                        result.two_byte_data().cast_mut().add(index),
                        piece_len,
                    )
                };
                match flat.width() {
                    StringWidth::OneByte => {
                        for (dest, &byte) in dest
                            .iter_mut()
                            .zip(&flat.as_one_byte_slice()[start..start + piece_len])
                        {
                            *dest = u16::from(byte);
                        }
                    }
                    StringWidth::TwoByte => {
                        dest.copy_from_slice(&flat.as_two_byte_slice()[start..start + piece_len]);
                    }
                }
            }
        }
        index += piece_len;
    }
    index
}

/// Streaming piece iterator with an inline stack: flat and
/// sliced strings (the common segment shapes) and shallow ropes
/// allocate nothing; only deep ropes spill to a Vec.
pub(crate) struct StringPieces {
    // Uninitialized inline stack: zeroing an array of options on
    // every segment copy measurably taxed join/concat_all.
    stack: [std::mem::MaybeUninit<HeapPtr<StringValue>>; 16],
    stack_len: usize,
    overflow: Vec<HeapPtr<StringValue>>,
}

impl StringPieces {
    pub(crate) fn new(string: HeapPtr<StringValue>) -> Self {
        let mut pieces = Self {
            // SAFETY: array of MaybeUninit, slots below stack_len
            // are written before they are read.
            stack: unsafe { std::mem::MaybeUninit::uninit().assume_init() },
            stack_len: 0,
            overflow: Vec::new(),
        };
        pieces.push(string);
        pieces
    }

    fn push(&mut self, string: HeapPtr<StringValue>) {
        if self.stack_len < self.stack.len() && self.overflow.is_empty() {
            self.stack[self.stack_len].write(string);
            self.stack_len += 1;
        } else {
            self.overflow.push(string);
        }
    }

    fn pop(&mut self) -> Option<HeapPtr<StringValue>> {
        if let Some(string) = self.overflow.pop() {
            return Some(string);
        }
        if self.stack_len == 0 {
            return None;
        }
        self.stack_len -= 1;
        // SAFETY: slot was written by push.
        Some(unsafe { self.stack[self.stack_len].assume_init_read() })
    }
}

impl Iterator for StringPieces {
    type Item = StringPiece;

    fn next(&mut self) -> Option<StringPiece> {
        loop {
            let current = self.pop()?;
            if current.is_empty() {
                continue;
            }
            if current.is_flat() {
                return Some((current.as_flat(), 0, current.len()));
            }
            if let Some(concat) = current.as_concat_opt() {
                match concat.right {
                    None => return Some((concat.left.as_flat(), 0, current.len())),
                    Some(right) => {
                        self.push(right);
                        self.push(concat.left);
                    }
                }
            } else {
                let sliced = current.as_sliced();
                if sliced.is_forwarded() {
                    return Some((sliced.parent, 0, current.len()));
                }
                return Some((sliced.parent, sliced.offset, current.len()));
            }
        }
    }
}

/// Concatenations to descend for one code unit before flattening pays.
const MAX_CODE_UNIT_DEPTH: usize = 8;

/// `string_code_unit_at`, or None if the code unit is too deep in a rope.
#[inline]
fn string_code_unit_near(string: HeapPtr<StringValue>, mut index: u32) -> Option<CodeUnit> {
    let mut current = string;
    for _ in 0..MAX_CODE_UNIT_DEPTH {
        let Some(concat) = current.as_concat_opt() else {
            return Some(string_code_unit_at(current, index));
        };
        match concat.right {
            None => return Some(concat.left.as_flat().code_unit_at(index)),
            Some(_) if index < concat.left.len() => current = concat.left,
            Some(right) => {
                index -= concat.left.len();
                current = right;
            }
        }
    }
    None
}

/// Read one code unit through concat/sliced representation
/// without flattening. Index must be in range. Iterative, so
/// rope depth is not a stack hazard.
#[inline]
pub(crate) fn string_code_unit_at(string: HeapPtr<StringValue>, mut index: u32) -> CodeUnit {
    let mut current = string;
    loop {
        if current.is_flat() {
            return current.as_flat().code_unit_at(index);
        }
        if let Some(concat) = current.as_concat_opt() {
            match concat.right {
                None => return concat.left.as_flat().code_unit_at(index),
                Some(right) => {
                    if index < concat.left.len() {
                        current = concat.left;
                    } else {
                        index -= concat.left.len();
                        current = right;
                    }
                }
            }
        } else {
            let sliced = current.as_sliced();
            if sliced.is_forwarded() {
                return sliced.parent.code_unit_at(index);
            }
            return sliced.parent.code_unit_at(sliced.offset + index);
        }
    }
}

/// Content equality for any representation, without flattening
/// or allocating on the GC heap.
pub(crate) fn string_values_equal(left: HeapPtr<StringValue>, right: HeapPtr<StringValue>) -> bool {
    if left.len() != right.len() {
        return false;
    }
    if left.ptr_eq(&right) {
        return true;
    }
    if let (Some(left_flat), Some(right_flat)) =
        (left.as_flat_if_available(), right.as_flat_if_available())
    {
        return left_flat == right_flat;
    }
    compare_string_pieces(left, 0, right, 0, None) == Ordering::Equal
}

/// Compare two strings lexicographically by code unit through
/// their pieces, starting at the given code-unit offsets. With
/// `limit`, at most that many code units are compared and the
/// left side is assumed to have at least that many remaining
/// (substring equality); without it, the shorter total length
/// breaks a prefix tie. Allocates nothing for shallow ropes.
pub(crate) fn compare_string_pieces(
    left: HeapPtr<StringValue>,
    left_skip: u32,
    right: HeapPtr<StringValue>,
    right_skip: u32,
    limit: Option<u32>,
) -> Ordering {
    struct Cursor {
        pieces: StringPieces,
        piece: Option<StringPiece>,
        offset: u32,
        remaining: u32,
    }
    impl Cursor {
        fn new(string: HeapPtr<StringValue>, mut skip: u32) -> Self {
            let mut cursor = Self {
                pieces: StringPieces::new(string),
                piece: None,
                offset: 0,
                remaining: 0,
            };
            cursor.refill();
            while skip > 0 && cursor.piece.is_some() {
                let take = skip.min(cursor.remaining);
                cursor.offset += take;
                cursor.remaining -= take;
                skip -= take;
                if cursor.remaining == 0 {
                    cursor.refill();
                }
            }
            cursor
        }
        fn refill(&mut self) {
            self.piece = self.pieces.next();
            self.offset = 0;
            self.remaining = self.piece.map_or(0, |piece| piece.2);
        }
        fn advance(&mut self, take: u32) {
            self.offset += take;
            self.remaining -= take;
            if self.remaining == 0 {
                self.refill();
            }
        }
    }

    let mut left = Cursor::new(left, left_skip);
    let mut right = Cursor::new(right, right_skip);
    let mut compared = 0u32;
    loop {
        if let Some(limit) = limit
            && compared >= limit
        {
            return Ordering::Equal;
        }
        let (Some((lflat, lstart, _)), Some((rflat, rstart, _))) = (left.piece, right.piece) else {
            return match (left.piece, right.piece) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Less,
                (Some(_), None) => Ordering::Greater,
                _ => unreachable!(),
            };
        };
        let mut take = left.remaining.min(right.remaining);
        if let Some(limit) = limit {
            take = take.min(limit - compared);
        }
        let lstart = string_index_to_usize(lstart + left.offset);
        let rstart = string_index_to_usize(rstart + right.offset);
        let take_usize = string_index_to_usize(take);
        let ordering = match (lflat.width(), rflat.width()) {
            (StringWidth::OneByte, StringWidth::OneByte) => lflat.as_one_byte_slice()
                [lstart..lstart + take_usize]
                .cmp(&rflat.as_one_byte_slice()[rstart..rstart + take_usize]),
            (StringWidth::TwoByte, StringWidth::TwoByte) => lflat.as_two_byte_slice()
                [lstart..lstart + take_usize]
                .cmp(&rflat.as_two_byte_slice()[rstart..rstart + take_usize]),
            _ => {
                let mut ordering = Ordering::Equal;
                for i in 0..take {
                    let lunit = lflat.code_unit_at((lstart as u32) + i);
                    let runit = rflat.code_unit_at((rstart as u32) + i);
                    if lunit != runit {
                        ordering = lunit.cmp(&runit);
                        break;
                    }
                }
                ordering
            }
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
        compared += take;
        left.advance(take);
        right.advance(take);
    }
}

// Ensure that data will be aligned if placed after the rest of the fields
static_assert!(FlatString::DATA_OFFSET.is_multiple_of(align_of::<u16>()));

/// An iterator over the code units of a string. Is not GC-safe.
#[derive(Clone)]
pub struct UnsafeCodeUnitIterator {
    iter: CodeUnitIterator,
}

impl UnsafeCodeUnitIterator {
    fn new_one_byte(ptr: *const u8, end: *const u8) -> Self {
        Self { iter: CodeUnitIterator::new_one_byte(ptr, end) }
    }

    fn new_two_byte(ptr: *const u16, end: *const u16) -> Self {
        Self { iter: CodeUnitIterator::new_two_byte(ptr, end) }
    }

    fn from_one_byte(string: HeapPtr<FlatString>) -> Self {
        let bounds = string.as_one_byte_slice().as_ptr_range();
        Self::new_one_byte(bounds.start, bounds.end)
    }

    fn from_two_byte(string: HeapPtr<FlatString>) -> Self {
        let bounds = string.as_two_byte_slice().as_ptr_range();
        Self::new_two_byte(bounds.start, bounds.end)
    }

    fn from_one_byte_slice(string: HeapPtr<FlatString>, start: u32, end: u32) -> Self {
        let slice =
            &string.as_one_byte_slice()[string_index_to_usize(start)..string_index_to_usize(end)];
        let bounds = slice.as_ptr_range();
        Self::new_one_byte(bounds.start, bounds.end)
    }

    fn from_two_byte_slice(string: HeapPtr<FlatString>, start: u32, end: u32) -> Self {
        let slice =
            &string.as_two_byte_slice()[string_index_to_usize(start)..string_index_to_usize(end)];
        let bounds = slice.as_ptr_range();
        Self::new_two_byte(bounds.start, bounds.end)
    }

    pub fn ptr(&self) -> *const u8 {
        self.iter.ptr()
    }

    pub fn end_ptr(&self) -> *const u8 {
        self.iter.ptr_back()
    }

    pub fn advance_by(&mut self, n: usize) {
        self.iter.advance_by(n)
    }

    pub fn width(&self) -> StringWidth {
        self.iter.width()
    }

    pub fn consume_equals(&mut self, other: &mut UnsafeCodeUnitIterator) -> bool {
        self.iter.consume_equals(&mut other.iter)
    }
}

impl Iterator for UnsafeCodeUnitIterator {
    type Item = CodeUnit;

    fn next(&mut self) -> Option<Self::Item> {
        self.iter.next()
    }
}

impl DoubleEndedIterator for UnsafeCodeUnitIterator {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.iter.next_back()
    }
}

impl GenericCodeUnitIterator for UnsafeCodeUnitIterator {
    fn peek(&self) -> Option<CodeUnit> {
        self.iter.peek()
    }
}

/// An iterator over the code units of a string. Is GC-safe.
#[derive(Clone)]
pub struct SafeCodeUnitIterator {
    // String that is being iterated over
    string: HeapPtr<FlatString>,
    // Index of the next code unit to return in the string
    index: u32,
}

impl SafeCodeUnitIterator {
    fn from_string(string: Handle<FlatString>) -> Self {
        SafeCodeUnitIterator { string: *string, index: 0 }
    }
}

impl Iterator for SafeCodeUnitIterator {
    type Item = CodeUnit;

    fn next(&mut self) -> Option<Self::Item> {
        let current_index = self.index;
        if current_index >= self.string.len {
            None
        } else {
            self.index += 1;
            Some(self.string.code_unit_at(current_index))
        }
    }
}

impl GenericCodeUnitIterator for SafeCodeUnitIterator {
    fn peek(&self) -> Option<CodeUnit> {
        let current_index = self.index;
        if current_index >= self.string.len {
            None
        } else {
            Some(self.string.code_unit_at(current_index))
        }
    }
}

/// An iterator over the code points of a string. Is not GC-safe.
pub struct UnsafeCodePointIterator {
    iter: CodePointIterator,
}

impl UnsafeCodePointIterator {
    fn new(iter: CodePointIterator) -> Self {
        Self { iter }
    }

    fn from_one_byte(string: HeapPtr<FlatString>) -> Self {
        let code_unit_iter = UnsafeCodeUnitIterator::from_one_byte(string);
        Self::new(CodePointIterator::new(code_unit_iter.iter))
    }

    fn from_two_byte(string: HeapPtr<FlatString>) -> Self {
        let code_unit_iter = UnsafeCodeUnitIterator::from_two_byte(string);
        Self::new(CodePointIterator::new(code_unit_iter.iter))
    }

    fn from_one_byte_slice(string: HeapPtr<FlatString>, start: u32, end: u32) -> Self {
        let code_unit_iter = UnsafeCodeUnitIterator::from_one_byte_slice(string, start, end);
        Self::new(CodePointIterator::new(code_unit_iter.iter))
    }

    fn from_two_byte_slice(string: HeapPtr<FlatString>, start: u32, end: u32) -> Self {
        let code_unit_iter = UnsafeCodeUnitIterator::from_two_byte_slice(string, start, end);
        Self::new(CodePointIterator::new(code_unit_iter.iter))
    }
}

impl Iterator for UnsafeCodePointIterator {
    type Item = CodePoint;

    fn next(&mut self) -> Option<Self::Item> {
        self.iter.next()
    }
}

impl DoubleEndedIterator for UnsafeCodePointIterator {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.iter.next_back()
    }
}

/// An iterator over the code points of a string. Is GC-safe.
pub type SafeCodePointIterator = GenericCodePointIterator<SafeCodeUnitIterator>;

impl SafeCodePointIterator {
    fn from_string(string: Handle<FlatString>) -> Self {
        Self::new(SafeCodeUnitIterator::from_string(string))
    }

    pub fn visit_pointers(&mut self, visitor: &mut impl HeapVisitor) {
        visitor.visit_pointer(&mut self.inner_mut().string);
    }
}

/// Break up string into sequences of valid code points and individual unpaired surrogates, then
/// apply a mapping function over valid strs leaving unpaired surrogates unchanged.
fn map_valid_substrings(iter: UnsafeCodePointIterator, f: impl Fn(&str) -> String) -> Wtf8String {
    let mut result = Wtf8String::new();
    let mut current_valid_substring = String::new();

    for code_point in iter {
        if let Some(char) = char::from_u32(code_point) {
            // Add this code point to the current valid range
            current_valid_substring.push(char);
        } else {
            // Found an unpaired surrogate. First flush the valid range up until this code point, if
            // there was a range.
            if !current_valid_substring.is_empty() {
                let mapped_string = f(&current_valid_substring);
                result.push_str(&mapped_string);
            }

            // Add the unpaired surrogate without modification
            result.push(code_point);

            current_valid_substring.clear();
        }
    }

    // Flush the final valid range if one exists
    if !current_valid_substring.is_empty() {
        let mapped_string = f(&current_valid_substring);
        result.push_str(&mapped_string);
    }

    result
}

impl HeapItem for StringValue {
    fn byte_size(string_value: HeapPtr<Self>) -> usize {
        if let Some(concat_string) = string_value.as_concat_opt() {
            ConcatString::byte_size(concat_string)
        } else if let Some(sliced) = string_value.as_sliced_opt() {
            SlicedString::byte_size(sliced)
        } else {
            FlatString::byte_size(string_value.as_flat())
        }
    }

    fn visit_pointers(string_value: HeapPtr<Self>, visitor: &mut impl HeapVisitor) {
        if let Some(concat_string) = string_value.as_concat_opt() {
            ConcatString::visit_pointers(concat_string, visitor)
        } else if let Some(sliced) = string_value.as_sliced_opt() {
            SlicedString::visit_pointers(sliced, visitor)
        } else {
            FlatString::visit_pointers(string_value.as_flat(), visitor)
        }
    }
}

impl HeapItem for ConcatString {
    fn byte_size(_: HeapPtr<Self>) -> usize {
        size_of::<ConcatString>()
    }

    fn visit_pointers(mut concat_string: HeapPtr<Self>, visitor: &mut impl HeapVisitor) {
        visitor.visit_pointer(&mut concat_string.shape);
        visitor.visit_pointer(&mut concat_string.left);
        visitor.visit_pointer_opt(&mut concat_string.right);
    }
}

impl HeapItem for SlicedString {
    fn byte_size(_: HeapPtr<Self>) -> usize {
        size_of::<SlicedString>()
    }

    fn visit_pointers(mut sliced: HeapPtr<Self>, visitor: &mut impl HeapVisitor) {
        visitor.visit_pointer(&mut sliced.shape);
        visitor.visit_pointer(&mut sliced.parent);
    }
}

impl HeapItem for FlatString {
    fn byte_size(flat_string: HeapPtr<Self>) -> usize {
        FlatString::calculate_size_in_bytes(flat_string.len, flat_string.width())
    }

    fn visit_pointers(mut flat_string: HeapPtr<Self>, visitor: &mut impl HeapVisitor) {
        visitor.visit_pointer(&mut flat_string.shape);
    }
}
