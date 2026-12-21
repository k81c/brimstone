use crate::{
    common::wtf_8::Wtf8String,
    must_a,
    parser::loc::{Loc, Pos},
    runtime::{
        Context, EvalResult, Handle, PropertyKey, Value,
        abstract_operations::create_data_property_or_throw,
        alloc_error::AllocResult,
        array_object::{array_create, create_dense_data_property},
        ordinary_object::ordinary_object_create,
        string_parsing::{StringLexer, parse_between_ptrs_to_f64_fast, skip_decimal_digits},
        string_value::StringValue,
    },
};

/// Simple AST for parsed JSON values.
pub enum JSONValue {
    Object { properties: Vec<(Wtf8String, JSONValue)>, loc: Loc },
    Array { elements: Vec<JSONValue>, loc: Loc },
    String { value: Wtf8String, loc: Loc },
    Number { value: f64, loc: Loc },
    Boolean { value: bool, loc: Loc },
    Null { loc: Loc },
}

/// The generated values from parsing JSON but in their original tree structure and with location
/// information. This is needed for source text access in JSON.parse's reviver function.
///
/// The original tree structure is needed since the structure of the parsed JSON value may be
/// changed during parsing when the reviver function is called.
pub struct JSONParseRecord {
    pub value: Handle<Value>,
    pub loc: Loc,
    pub children: Option<JSONParseRecordChildren>,
}

pub enum JSONParseRecordChildren {
    Elements(Vec<JSONParseRecord>),
    Properties(Vec<(Handle<PropertyKey>, JSONParseRecord)>),
}

pub fn parse_json(
    cx: Context,
    source_text: Handle<StringValue>,
    max_depth: u32,
) -> EvalResult<Option<JSONValue>> {
    let _native_guard = crate::runtime::native_guard::NativeGuard::new(cx)?;

    let mut lexer = StringLexer::new(source_text)?;

    // Could have leading whitespace
    skip_json_whitespace(&mut lexer);

    let mut depth_exceeded = false;
    let Some(value) = parse_json_value(&mut lexer, 1, max_depth, &mut depth_exceeded) else {
        if depth_exceeded {
            let error = crate::runtime::error::range_error_value(
                cx,
                "JSON nesting exceeds the configured depth limit",
            )?;
            return crate::eval_err!(error);
        }
        return Ok(None);
    };

    // Could have trailing whitespace
    skip_json_whitespace(&mut lexer);

    // Must be end of input otherwise is invalid JSON
    if !lexer.is_end() {
        return Ok(None);
    }

    Ok(Some(value))
}

fn parse_json_value(
    lexer: &mut StringLexer,
    depth: u32,
    max_depth: u32,
    depth_exceeded: &mut bool,
) -> Option<JSONValue> {
    // Stop before recursing into another container: 100k-deep input must not exhaust the Rust
    // stack. The caller turns the flag into a catchable RangeError.
    if depth > max_depth {
        *depth_exceeded = true;
        return None;
    }

    let start_pos = lexer.pos();
    if lexer.eat('{') {
        parse_json_object(lexer, start_pos, depth, max_depth, depth_exceeded)
    } else if lexer.eat('[') {
        parse_json_array(lexer, start_pos, depth, max_depth, depth_exceeded)
    } else if lexer.eat('"') {
        let string_value = parse_json_string(lexer)?;
        let loc = lexer.mark_loc(start_pos);
        Some(JSONValue::String { value: string_value, loc })
    } else if lexer.eat('t') {
        lexer.expect('r')?;
        lexer.expect('u')?;
        lexer.expect('e')?;

        let loc = lexer.mark_loc(start_pos);

        Some(JSONValue::Boolean { value: true, loc })
    } else if lexer.eat('f') {
        lexer.expect('a')?;
        lexer.expect('l')?;
        lexer.expect('s')?;
        lexer.expect('e')?;

        let loc = lexer.mark_loc(start_pos);

        Some(JSONValue::Boolean { value: false, loc })
    } else if lexer.eat('n') {
        lexer.expect('u')?;
        lexer.expect('l')?;
        lexer.expect('l')?;

        let loc = lexer.mark_loc(start_pos);

        Some(JSONValue::Null { loc })
    } else if lexer.current_is_decimal_digit() || lexer.current_equals('-') {
        parse_json_number(lexer, start_pos)
    } else {
        None
    }
}

fn skip_json_whitespace(lexer: &mut StringLexer) {
    while lexer.current_is_json_whitespace() {
        lexer.advance();
    }
}

fn parse_json_object(
    lexer: &mut StringLexer,
    start_pos: Pos,
    depth: u32,
    max_depth: u32,
    depth_exceeded: &mut bool,
) -> Option<JSONValue> {
    let mut properties = vec![];

    // Consume leading whitespace before the next character (key or closing brace)
    skip_json_whitespace(lexer);

    while !lexer.current_equals('}') && !lexer.is_end() {
        // Parse the string key
        lexer.expect('"')?;
        let key_string = parse_json_string(lexer)?;

        // Key separated by value by colon
        skip_json_whitespace(lexer);
        lexer.expect(':')?;

        // Parse the value
        skip_json_whitespace(lexer);
        let value = parse_json_value(lexer, depth + 1, max_depth, depth_exceeded)?;

        // Add the key value pair to the object
        properties.push((key_string, value));

        // There may be whitespace after the property and before the comma/closing brace
        skip_json_whitespace(lexer);

        if !lexer.eat(',') {
            break;
        }

        // There may be whitespace after the comma and before the next property
        skip_json_whitespace(lexer);

        // Trailing comma is not allowed
        if lexer.current_equals('}') {
            return None;
        }
    }

    lexer.expect('}')?;

    let loc = lexer.mark_loc(start_pos);

    Some(JSONValue::Object { properties, loc })
}

fn parse_json_array(
    lexer: &mut StringLexer,
    start_pos: Pos,
    depth: u32,
    max_depth: u32,
    depth_exceeded: &mut bool,
) -> Option<JSONValue> {
    let mut elements = vec![];

    // Consume leading whitespace before the next character (value or closing bracket)
    skip_json_whitespace(lexer);

    while !lexer.current_equals(']') && !lexer.is_end() {
        // Parse the array element
        let element = parse_json_value(lexer, depth + 1, max_depth, depth_exceeded)?;
        elements.push(element);

        // There may be whitespace after a value and before the comma/closing bracket
        skip_json_whitespace(lexer);

        if !lexer.eat(',') {
            break;
        }

        // There may be whitespace after the comma and before the next value
        skip_json_whitespace(lexer);

        // Trailing comma is not allowed
        if lexer.current_equals(']') {
            return None;
        }
    }

    lexer.expect(']')?;

    let loc = lexer.mark_loc(start_pos);

    Some(JSONValue::Array { elements, loc })
}

fn parse_json_string(lexer: &mut StringLexer) -> Option<Wtf8String> {
    let mut string = Wtf8String::new();

    while !lexer.current_equals('"') && !lexer.is_end() {
        // Fast path: copy a run of plain ASCII code units (no quote, backslash, control
        // character, or non-ASCII) in one slice copy instead of pushing unit by unit.
        if let Some(bytes) = lexer.remaining_one_byte() {
            let run = plain_ascii_run_one_byte(bytes);
            if run > 0 {
                string.push_bytes_unchecked(&bytes[..run]);
                lexer.advance_by(run);
                continue;
            }
        } else if let Some(units) = lexer.remaining_two_byte() {
            let run = plain_ascii_run_two_byte(units);
            if run > 0 {
                let mut chunk = [0u8; 64];
                let mut chunk_len = 0;
                for unit in &units[..run] {
                    chunk[chunk_len] = *unit as u8;
                    chunk_len += 1;
                    if chunk_len == chunk.len() {
                        string.push_bytes_unchecked(&chunk);
                        chunk_len = 0;
                    }
                }
                string.push_bytes_unchecked(&chunk[..chunk_len]);
                lexer.advance_by(run);
                continue;
            }
        }
        // Escape sequence which must be decoded
        if lexer.eat('\\') {
            if lexer.current_equals('"') {
                string.push_char('"');
                lexer.advance();
            } else if lexer.current_equals('\\') {
                string.push_char('\\');
                lexer.advance();
            } else if lexer.current_equals('/') {
                string.push_char('/');
                lexer.advance();
            } else if lexer.current_equals('b') {
                string.push_char('\x08');
                lexer.advance();
            } else if lexer.current_equals('f') {
                string.push_char('\x0C');
                lexer.advance();
            } else if lexer.current_equals('n') {
                string.push_char('\n');
                lexer.advance();
            } else if lexer.current_equals('r') {
                string.push_char('\r');
                lexer.advance();
            } else if lexer.current_equals('t') {
                string.push_char('\t');
                lexer.advance();
            } else if lexer.eat('u') {
                let mut code_point = 0;

                for _ in 0..4 {
                    code_point <<= 4;
                    code_point += lexer.current_hex_value()?;

                    lexer.advance();
                }

                string.push(code_point)
            } else {
                return None;
            }
        } else {
            let code_unit = lexer.current()?;
            // Control characters are not allowed
            if code_unit <= 0x1F {
                return None;
            }

            // Otherwise is a regular code unit which can be directly added to string
            string.push(code_unit as u32);
            lexer.advance();
        }
    }

    lexer.expect('"')?;

    Some(string)
}

/// Length of the prefix of `bytes` made of plain ASCII JSON string content: no quote,
/// backslash, control character (below 0x20), or non-ASCII byte. SWAR scan over 8 bytes at
/// a time; borrow propagation between lanes can only add false positives, which are
/// rechecked scalarly, never false negatives.
fn plain_ascii_run_one_byte(bytes: &[u8]) -> usize {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGHS: u64 = 0x8080_8080_8080_8080;

    let mut i = 0;
    while bytes.len() - i >= 8 {
        let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let has_zero_byte = |x: u64| x.wrapping_sub(ONES) & !x & HIGHS;
        let mask = has_zero_byte(word ^ (ONES * b'"' as u64))
            | has_zero_byte(word ^ (ONES * b'\\' as u64))
            | (word.wrapping_sub(ONES * 0x20) & !word & HIGHS)
            | (word & HIGHS);
        if mask == 0 {
            i += 8;
            continue;
        }
        i += (mask.trailing_zeros() / 8) as usize;
        break;
    }

    while i < bytes.len() {
        let byte = bytes[i];
        if !(0x20..0x80).contains(&byte) || byte == b'"' || byte == b'\\' {
            break;
        }
        i += 1;
    }
    i
}

/// Two-byte analogue of `plain_ascii_run_one_byte`.
fn plain_ascii_run_two_byte(units: &[u16]) -> usize {
    let mut i = 0;
    while i < units.len() {
        let unit = units[i];
        if !(0x20..0x80).contains(&unit) || unit == b'"' as u16 || unit == b'\\' as u16 {
            break;
        }
        i += 1;
    }
    i
}

/// Parse a JSON number following the syntax specified in ECMA-404
fn parse_json_number(lexer: &mut StringLexer, start_pos: Pos) -> Option<JSONValue> {
    let start_ptr = lexer.current_ptr();

    // ECMA-404 allows a single leading minus but no leading plus
    let has_sign = lexer.eat('-');

    // Sign must be followed by a digit
    if has_sign && !lexer.current_is_decimal_digit() {
        return None;
    }

    // ECMA-404 disallows leading zeros
    if lexer.current_equals('0') && matches!(lexer.peek_ascii_char(), Some('0'..='9')) {
        return None;
    }

    // Parse digits around optional dot
    let has_digits_before_dot = skip_decimal_digits(lexer);
    let has_dot = lexer.eat('.');
    let has_digits_after_dot = skip_decimal_digits(lexer);

    // ECMA-404 requires that there be a digit on both sides of the dot
    if has_dot && !(has_digits_before_dot && has_digits_after_dot) {
        return None;
    }

    // Parse optional exponent if the exponent starts with a valid exponent character.
    if (lexer.current_equals('e') || lexer.current_equals('E'))
        && matches!(lexer.peek_ascii_char(), Some('+' | '-' | '0'..='9'))
    {
        lexer.advance();

        // Optional sign in exponent
        if lexer.current_equals('-') || lexer.current_equals('+') {
            lexer.advance();
        }

        // Exponent must have some digits
        let has_digits_in_exponent = skip_decimal_digits(lexer);
        if !has_digits_in_exponent {
            return None;
        }
    }

    let end_ptr = lexer.current_ptr();
    let number = parse_between_ptrs_to_f64_fast(lexer, start_ptr, end_ptr);

    let loc = lexer.mark_loc(start_pos);

    Some(JSONValue::Number { value: number, loc })
}

/// Per-parse cache from object key text to its interned property key. JSON documents
/// typically repeat the same keys for every record; without this each occurrence allocates a
/// fresh string and re-interns it (hash + table lookup) during materialization. Entries are
/// keyed by a hash of the key text and verified against the interned key string itself, so
/// caching a key costs no extra allocation (important for small documents with no reuse).
struct PropertyKeyCache {
    entries: Vec<(u64, Handle<PropertyKey>)>,
    /// Total keys seen; caching only starts once a document has enough keys that reuse is
    /// plausible, so tiny documents pay no cache overhead at all.
    seen: usize,
}

impl PropertyKeyCache {
    fn new() -> Self {
        PropertyKeyCache { entries: Vec::new(), seen: 0 }
    }

    fn get(
        &mut self,
        mut cx: Context,
        key_string: &Wtf8String,
    ) -> AllocResult<Handle<PropertyKey>> {
        self.seen += 1;
        let caching = self.seen >= 16 || !self.entries.is_empty();

        // FNV-1a over the WTF-8 bytes, seeded with the length.
        let mut hash = 0xcbf29ce484222325u64 ^ (key_string.len() as u64);
        for byte in key_string.as_bytes() {
            hash ^= *byte as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }

        for (cached_hash, cached_key) in &self.entries {
            if !caching {
                break;
            }
            if *cached_hash == hash && key_string_equals(key_string, *cached_key) {
                return Ok(*cached_key);
            }
        }

        let key_value = must_a!(cx.alloc_wtf8_string_ptr(key_string))
            .as_string()
            .to_handle();
        let key = PropertyKey::string(cx, key_value)?.to_handle(cx);

        // Bound the cache; documents with very many distinct keys fall back to interning
        // each occurrence as before rather than paying linear scans over a huge cache.
        // Array-index keys are not cached (their text form is not stored on the key).
        if caching && self.entries.len() < 64 && key.is_string() {
            self.entries.push((hash, key));
        }

        Ok(key)
    }
}

/// Whether the WTF-8 key text equals the interned string property key, comparing code
/// points (the two encodings differ for non-ASCII text).
fn key_string_equals(key_string: &Wtf8String, key: Handle<PropertyKey>) -> bool {
    let Some(flat) = (*key.as_string()).as_flat_if_available() else {
        return false;
    };
    let mut key_code_points = key_string.iter_code_points();
    let mut flat_code_points = flat.iter_code_points();
    loop {
        match (key_code_points.next(), flat_code_points.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if a == b => {}
            _ => return false,
        }
    }
}

impl JSONValue {
    pub fn to_js_value(&self, cx: Context) -> EvalResult<Handle<Value>> {
        self.to_js_value_inner(cx, &mut PropertyKeyCache::new())
    }

    fn to_js_value_inner(
        &self,
        mut cx: Context,
        key_cache: &mut PropertyKeyCache,
    ) -> EvalResult<Handle<Value>> {
        let value = match self {
            Self::Null { .. } => cx.null(),
            Self::Boolean { value, .. } => cx.bool(*value),
            Self::Number { value, .. } => cx.number(*value),
            Self::String { value, .. } => cx.alloc_wtf8_string(value)?.into(),
            Self::Array { elements, .. } => {
                let array = array_create(cx, elements.len() as u64, None)?;

                for (i, value) in elements.iter().enumerate() {
                    let value = value.to_js_value_inner(cx, key_cache)?;
                    create_dense_data_property(cx, array.into(), i as u64, value)?;
                }

                array.into()
            }
            Self::Object { properties, .. } => {
                let object = ordinary_object_create(cx)?;

                for (key_string, value) in properties {
                    let key = key_cache.get(cx, key_string)?;
                    let value = value.to_js_value_inner(cx, key_cache)?;

                    must_a!(create_data_property_or_throw(cx, object, key, value));
                }

                object.into()
            }
        };

        Ok(value)
    }

    pub fn to_json_parse_record(&self, cx: Context) -> EvalResult<JSONParseRecord> {
        self.to_json_parse_record_inner(cx, &mut PropertyKeyCache::new())
    }

    fn to_json_parse_record_inner(
        &self,
        mut cx: Context,
        key_cache: &mut PropertyKeyCache,
    ) -> EvalResult<JSONParseRecord> {
        match self {
            Self::Null { loc } => {
                let null_value = cx.null();
                Ok(JSONParseRecord::new(null_value, *loc))
            }
            Self::Boolean { value, loc } => {
                let bool_value = cx.bool(*value);
                Ok(JSONParseRecord::new(bool_value, *loc))
            }
            Self::Number { value, loc } => {
                let number_value = cx.number(*value);
                Ok(JSONParseRecord::new(number_value, *loc))
            }
            Self::String { value, loc } => {
                let string_value = cx.alloc_wtf8_string(value)?.as_value();
                Ok(JSONParseRecord::new(string_value, *loc))
            }
            Self::Array { elements, loc } => {
                let array = array_create(cx, elements.len() as u64, None)?;

                let mut record_elements = vec![];

                for (i, json_value) in elements.iter().enumerate() {
                    let parse_record = json_value.to_json_parse_record_inner(cx, key_cache)?;
                    let value = parse_record.value;
                    record_elements.push(parse_record);

                    create_dense_data_property(cx, array.into(), i as u64, value)?;
                }

                Ok(JSONParseRecord::new_array(array.as_value(), *loc, record_elements))
            }
            Self::Object { properties, loc } => {
                let object = ordinary_object_create(cx)?;

                let mut record_properties = vec![];

                for (key_string, json_value) in properties {
                    let key = key_cache.get(cx, key_string)?;

                    let value_record = json_value.to_json_parse_record_inner(cx, key_cache)?;
                    let value = value_record.value;
                    record_properties.push((key, value_record));

                    must_a!(create_data_property_or_throw(cx, object, key, value));
                }

                Ok(JSONParseRecord::new_object(object.as_value(), *loc, record_properties))
            }
        }
    }
}

impl JSONParseRecord {
    pub fn new(value: Handle<Value>, loc: Loc) -> Self {
        Self { value, loc, children: None }
    }

    pub fn new_object(
        value: Handle<Value>,
        loc: Loc,
        properties: Vec<(Handle<PropertyKey>, JSONParseRecord)>,
    ) -> Self {
        Self {
            value,
            loc,
            children: Some(JSONParseRecordChildren::Properties(properties)),
        }
    }

    pub fn new_array(value: Handle<Value>, loc: Loc, elements: Vec<JSONParseRecord>) -> Self {
        Self {
            value,
            loc,
            children: Some(JSONParseRecordChildren::Elements(elements)),
        }
    }
}
