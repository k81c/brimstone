//! Typed array element and length access for native code.

use std::mem::{MaybeUninit, size_of, transmute};

use super::*;
use crate::runtime::intrinsics::{
    array_buffer_object::ArrayBufferObject,
    rust_runtime::{RuntimeFunction, is_builtin_function},
    typed_array::UInt8ArrayObject,
};

// Field offsets read by generated code. All typed array kinds share one
// `extend_object!` layout: the 32 byte object header, then viewed_array_buffer,
// byte_length, array_length and byte_offset. The fields are private to their
// modules, so `typed_array_layout_matches_accessors` checks these offsets
// against the accessors.
const OBJECT_HEADER_SIZE: usize = 32;
const OPTION_SIZE: usize = size_of::<Option<usize>>();

pub(in crate::runtime::bytecode) const BUFFER_OFFSET: usize = OBJECT_HEADER_SIZE;
const BYTE_LENGTH_OFFSET: usize = BUFFER_OFFSET + 8;
const ARRAY_LENGTH_OFFSET: usize = BYTE_LENGTH_OFFSET + OPTION_SIZE;
pub(in crate::runtime::bytecode) const BYTE_OFFSET_OFFSET: usize =
    ARRAY_LENGTH_OFFSET + OPTION_SIZE;

pub(in crate::runtime::bytecode) const BUFFER_BYTE_LENGTH_OFFSET: usize = OBJECT_HEADER_SIZE;
pub(in crate::runtime::bytecode) const BUFFER_DATA_OFFSET: usize =
    BUFFER_BYTE_LENGTH_OFFSET + 8 + OPTION_SIZE;

/// Start of the bytes in a ByteArray, after its shape and length.
pub(in crate::runtime::bytecode) const BYTE_ARRAY_DATA_OFFSET: usize = 16;

/// Word index of the payload in `Option<usize>`. The other word is the tag,
/// which is zero only for None.
const OPTION_PAYLOAD_WORD: usize = {
    let words: [usize; 2] = unsafe { transmute(Some(7usize)) };
    let none: [MaybeUninit<usize>; 2] = unsafe { transmute(None::<usize>) };
    let payload = if words[0] == 7 { 0 } else { 1 };
    assert!(words[payload] == 7 && words[1 - payload] == 1);
    assert!(unsafe { none[1 - payload].assume_init() } == 0);
    payload
};

pub(in crate::runtime::bytecode) const BYTE_LENGTH_VALUE_OFFSET: usize =
    BYTE_LENGTH_OFFSET + OPTION_PAYLOAD_WORD * 8;
pub(in crate::runtime::bytecode) const ARRAY_LENGTH_TAG_OFFSET: usize =
    ARRAY_LENGTH_OFFSET + (1 - OPTION_PAYLOAD_WORD) * 8;
pub(in crate::runtime::bytecode) const ARRAY_LENGTH_VALUE_OFFSET: usize =
    ARRAY_LENGTH_OFFSET + OPTION_PAYLOAD_WORD * 8;

const _: () = assert!(size_of::<UInt8ArrayObject>() == BYTE_OFFSET_OFFSET + 8);
const _: () = assert!(size_of::<ArrayBufferObject>() == BUFFER_DATA_OFFSET + 8);

/// Element read with the interpreter's fast path. Covers what generated code
/// leaves out: Float16, length-tracking arrays, and detached or out of bounds
/// reads. Does not allocate or run user code.
#[inline(always)]
pub(super) fn try_get_element(object: Value, key: Value) -> Option<Value> {
    if !object.is_pointer() || !key.is_smi() {
        return None;
    }
    let object = object.as_pointer();
    // A negative index casts to one that always fails the bounds check.
    typed_array_fast_get(object, object.shape().kind(), key.as_smi() as usize)
}

/// Element write counterpart of `try_get_element`. False if the receiver is
/// not a typed array or the value is not a number.
#[inline(always)]
pub(super) fn try_set_element(object: Value, key: Value, value: Value) -> bool {
    if !object.is_pointer() || !key.is_smi() {
        return false;
    }
    let object = object.as_pointer();
    typed_array_fast_set(object, object.shape().kind(), key.as_smi() as usize, value)
}

/// Result of the `length` getter found by a named read, when the getter is the
/// intrinsic one and the receiver is a typed array. The getter runs no user
/// code, so the read can finish without leaving native code.
#[inline]
pub(super) fn try_length_getter(receiver: Value, getter: HeapPtr<ObjectValue>) -> Option<Value> {
    if !receiver.is_object() || !receiver.as_object().is_typed_array() {
        return None;
    }
    // The getter does not depend on its realm.
    if !is_builtin_function(getter.into(), RuntimeFunction::TypedArrayPrototype_length, None) {
        return None;
    }
    // The length fields have the same layout for every kind.
    let array = receiver.as_pointer().cast::<UInt8ArrayObject>();
    // Length-tracking arrays derive their length from the element size.
    let length = array.array_length()?;
    let bytes =
        unsafe { *(array.as_ptr().cast::<u8>().add(BYTE_LENGTH_VALUE_OFFSET) as *const usize) };
    let buffer = array.viewed_array_buffer_ptr();
    if buffer.is_detached() || array.byte_offset() + bytes > buffer.byte_length() {
        return Some(Value::smi(0));
    }
    Some(Value::number(length as f64))
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use crate::{
        common::wtf_8::Wtf8String,
        parser::source::Source,
        runtime::{ContextBuilder, get},
    };

    unsafe fn word<T>(object: HeapPtr<T>, offset: usize) -> usize {
        unsafe { *(object.as_ptr().cast::<u8>().add(offset) as *const usize) }
    }

    #[test]
    fn typed_array_layout_matches_accessors() {
        let script = "var fixed = new Uint8Array(new ArrayBuffer(64), 3, 20);
            var tracking = new Uint8Array(new ArrayBuffer(8, { maxByteLength: 16 }));";
        let source =
            Rc::new(Source::new_for_string("<layout>", Wtf8String::from_str(script)).unwrap());
        let cx = ContextBuilder::new().build().unwrap();
        cx.execute_then_drop(|mut cx| {
            assert!(cx.evaluate_script(source).is_ok());
            let mut read = |name: &str| {
                let key = cx.alloc_string(name).ok().unwrap();
                let key = PropertyKey::string_handle(cx, key).unwrap();
                let global = cx.initial_realm().global_object_ptr().to_handle().into();
                get(cx, global, key)
                    .ok()
                    .unwrap()
                    .as_pointer()
                    .cast::<UInt8ArrayObject>()
            };

            let array = read("fixed");
            let buffer = array.viewed_array_buffer_ptr();
            let data = buffer.data_ptr().unwrap();
            unsafe {
                assert_eq!(word(array, BUFFER_OFFSET), buffer.as_ptr().addr());
                assert_eq!(word(array, BYTE_LENGTH_VALUE_OFFSET), 20);
                assert_ne!(word(array, ARRAY_LENGTH_TAG_OFFSET), 0);
                assert_eq!(Some(word(array, ARRAY_LENGTH_VALUE_OFFSET)), array.array_length());
                assert_eq!(word(array, BYTE_OFFSET_OFFSET), array.byte_offset());
                assert_eq!(word(buffer, BUFFER_BYTE_LENGTH_OFFSET), buffer.byte_length());
                assert_eq!(word(buffer, BUFFER_DATA_OFFSET), data.as_ptr().addr());
                assert_eq!(
                    data.as_ptr().cast::<u8>().add(BYTE_ARRAY_DATA_OFFSET),
                    data.as_slice().as_ptr().cast_mut()
                );
            }

            let array = read("tracking");
            assert_eq!(array.array_length(), None);
            assert_eq!(unsafe { word(array, ARRAY_LENGTH_TAG_OFFSET) }, 0);
        });
    }
}
