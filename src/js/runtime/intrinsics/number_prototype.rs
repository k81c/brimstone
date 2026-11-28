use num_bigint::BigUint;
use num_traits::ToPrimitive;

use crate::{
    intrinsic_methods,
    runtime::{
        Context, Handle,
        alloc_error::AllocResult,
        error::{range_error, type_error},
        eval_result::EvalResult,
        intrinsic_builder::IntrinsicBuilder,
        intrinsics::{intrinsics::Intrinsic, number_object::NumberObject},
        object_value::ObjectValue,
        realm::Realm,
        to_string,
        type_utilities::{number_to_string, to_integer_or_infinity},
        value::Value,
    },
    runtime_fn,
};

pub struct NumberPrototype;

impl NumberPrototype {
    /// Properties of the Number Prototype Object (https://tc39.es/ecma262/#sec-properties-of-the-number-prototype-object)
    pub fn new(cx: Context, realm: Handle<Realm>) -> AllocResult<Handle<ObjectValue>> {
        let object_proto = realm.get_intrinsic(Intrinsic::ObjectPrototype);
        let object = NumberObject::new_with_proto(cx, object_proto, 0.0)?.as_object();
        let mut builder = IntrinsicBuilder::ordinary(cx, realm, object);

        // Constructor property is added once NumberConstructor has been created
        intrinsic_methods!(cx, builder, {
            to_exponential   NumberPrototype_to_exponential   (1),
            to_fixed         NumberPrototype_to_fixed         (1),
            to_locale_string NumberPrototype_to_locale_string (0),
            to_precision     NumberPrototype_to_precision     (1),
            to_string        NumberPrototype_to_string        (1),
            value_of         NumberPrototype_value_of         (0),
        });

        builder.build()
    }

    runtime_fn! {
    /// Number.prototype.toExponential (https://tc39.es/ecma262/#sec-number.prototype.toexponential)
    fn to_exponential(cx, this_value, arguments) {
        let number_value = this_number_value(cx, this_value, "toExponential")?;
        let mut number = number_value.as_number();

        let fraction_digits_arg = arguments.get(cx, 0);
        let num_fraction_digits = to_integer_or_infinity(cx, fraction_digits_arg)?;

        if !number.is_finite() {
            return Ok(to_string(cx, number_value.to_handle(cx))?.as_value());
        }

        if !(0.0..=100.0).contains(&num_fraction_digits) {
            return range_error(
                cx,
                "Number.prototype.toExponential fraction digits must be between 0 and 100",
            );
        }

        // If number of fraction digits is not specified then we need to use the minimum number of
        // digits required to uniquely represent the number. Use Rust's default exponential
        // formatting for this, with some tweaks.
        if fraction_digits_arg.is_undefined() {
            let mut formatted = format!("{number:e}");

            // Exponent must include an explicit '+' sign, unlike Rust's default formatting
            let exponent_index = formatted.find('e').unwrap();
            if formatted.as_bytes()[exponent_index + 1] != b'-' {
                formatted.insert(exponent_index + 1, '+');
            }

            return Ok(cx.alloc_string(&formatted)?.as_value());
        }

        // Otherwise format string ourselves so that we control rounding to precision. We cannot
        // use Rust's default exponential formatting with precision as it will round ties in the
        // non-fractional component to even.
        //
        // e.g. if using Rust, (25).toPrecision(0) == '2e+1' while (35).toPrecision(0) == '4e+1'
        let mut result = String::new();

        if number < 0.0 {
            number = -number;
            result.push('-');
        }

        let exponent;
        let mantissa;

        if number == 0.0 {
            exponent = 0;
            mantissa = "0".repeat(num_fraction_digits as usize + 1);
        } else {
            (exponent, mantissa) =
                to_exponent_and_mantissa(number, num_fraction_digits as usize + 1);
        }

        // Insert decimal point after first digit (if there are any fractional digits)
        if num_fraction_digits != 0.0 {
            result.push_str(&mantissa[..1]);
            result.push('.');
            result.push_str(&mantissa[1..]);
        } else {
            result.push_str(&mantissa);
        }

        // Add exponent, with explicitly '+' or '-' sign
        result.push('e');

        if exponent >= 0 {
            result.push('+');
        }

        result.push_str(&exponent.to_string());

        Ok(cx.alloc_string(&result)?.as_value())
    }}

    runtime_fn! {
    /// Number.prototype.toFixed (https://tc39.es/ecma262/#sec-number.prototype.tofixed)
    fn to_fixed(cx, this_value, arguments) {
        let number_value = this_number_value(cx, this_value, "toFixed")?;
        let mut number = number_value.as_number();

        let fraction_digits_arg = arguments.get(cx, 0);
        let num_fraction_digits = to_integer_or_infinity(cx, fraction_digits_arg)?;
        if !num_fraction_digits.is_finite() || !(0.0..=100.0).contains(&num_fraction_digits) {
            return range_error(
                cx,
                "Number.prototype.toFixed fraction digits must be between 0 and 100",
            );
        }

        let num_fraction_digits = num_fraction_digits as u8;

        if !number.is_finite() {
            return Ok(cx.alloc_string(&number_to_string(number))?.as_value());
        }

        let is_negative = number < 0.0;
        if is_negative {
            number = -number;
        }

        let mut m;
        if number >= 1e21 {
            m = number_to_string(number)
        } else {
            if number == 0.0 {
                number = 0.0;
            }

            let mut buf = ryu_js::Buffer::new();
            m = buf.format_to_fixed(number, num_fraction_digits).to_string();
        };

        if is_negative {
            m = format!("-{m}");
        }

        Ok(cx.alloc_string(&m)?.as_value())
    }}

    runtime_fn! {
    /// Number.prototype.toLocaleString (https://tc39.es/ecma262/#sec-number.prototype.tolocalestring)
    fn to_locale_string(cx, this_value, _) {
        Self::to_string_impl(cx, this_value, cx.undefined(), "toLocaleString")
    }}

    runtime_fn! {
    /// Number.prototype.toPrecision (https://tc39.es/ecma262/#sec-number.prototype.toprecision)
    fn to_precision(cx, this_value, arguments) {
        let number_value = this_number_value(cx, this_value, "toPrecision")?;

        let precision_arg = arguments.get(cx, 0);
        if precision_arg.is_undefined() {
            return Ok(to_string(cx, number_value.to_handle(cx))?.as_value());
        }

        let precision = to_integer_or_infinity(cx, precision_arg)?;
        if !number_value.as_number().is_finite() {
            return Ok(to_string(cx, number_value.to_handle(cx))?.as_value());
        }

        let precision = precision as i64;
        if !(1..=100).contains(&precision) {
            return range_error(
                cx,
                "Number.prototype.toPrecision precision must be between 1 and 100",
            );
        }
        let precision = precision as i32;

        let mut result = String::new();

        let mut number = number_value.as_number();

        if number < 0.0 {
            number = -number;
            result.push('-');
        }

        // Exponent and mantissa ("e" and "m") from spec
        let mut exponent;
        let mut mantissa;

        if number == 0.0 {
            exponent = 0;
            mantissa = "0".repeat(precision as usize);
        } else {
            (exponent, mantissa) = to_exponent_and_mantissa(number, precision as usize);

            // Back to format from the spec now that we have calculated the exponent and mantissa
            if exponent < -6 || exponent >= precision {
                if precision != 1 {
                    mantissa.insert(1, '.');
                }

                let sign = if exponent > 0 {
                    '+'
                } else {
                    exponent = -exponent;
                    '-'
                };

                result.push_str(&mantissa);
                result.push('e');
                result.push(sign);
                result.push_str(&exponent.to_string());

                return Ok(cx.alloc_string(&result)?.as_value());
            }
        }

        if exponent == precision - 1 {
            result.push_str(&mantissa);
        } else if exponent >= 0 {
            let period_index = usize::min((exponent + 1) as usize, mantissa.len());
            result.push_str(&mantissa[..period_index]);
            result.push('.');
            result.push_str(&mantissa[period_index..]);
        } else {
            result.push_str("0.");
            result.push_str(&"0".repeat(-(exponent + 1) as usize));
            result.push_str(&mantissa);
        }

        Ok(cx.alloc_string(&result)?.as_value())
    }}

    runtime_fn! {
    /// Number.prototype.toString (https://tc39.es/ecma262/#sec-number.prototype.tostring)
    fn to_string(cx, this_value, arguments) {
        let radix_arg = arguments.get(cx, 0);
        Self::to_string_impl(cx, this_value, radix_arg, "toString")
    }}

    fn to_string_impl(
        mut cx: Context,
        this_value: Handle<Value>,
        radix: Handle<Value>,
        method_name: &str,
    ) -> EvalResult<Handle<Value>> {
        let number_value = this_number_value(cx, this_value, method_name)?;

        let radix = if radix.is_undefined() {
            10
        } else {
            if radix.is_smi() {
                let radix = radix.as_smi();

                if !(2..=36).contains(&radix) {
                    return range_error(
                        cx,
                        &format!("Number.prototype.{} radix must be between 2 and 36", method_name),
                    );
                }

                radix
            } else {
                let radix = to_integer_or_infinity(cx, radix)?;

                if !(2.0..=36.0).contains(&radix) {
                    return range_error(
                        cx,
                        &format!("Number.prototype.{} radix must be between 2 and 36", method_name),
                    );
                }

                radix as i32
            }
        };

        if number_value.is_nan() {
            return Ok(cx.names.nan().as_string().as_value());
        } else if number_value.as_number() == 0.0 {
            // `Value::is_zero()` only matches the double encoding, so SMI-encoded 0 would fall
            // through to the radix helper (which requires a strictly positive value).
            return Ok(cx.names.zero().as_string().as_value());
        } else if number_value.is_infinity() {
            return if number_value.as_number() == f64::INFINITY {
                Ok(cx.names.infinity().as_string().as_value())
            } else {
                Ok(cx.names.negative_infinity_literal().as_string().as_value())
            };
        }

        if radix == 10 {
            let str = if number_value.is_smi() {
                number_value.as_smi().to_string()
            } else {
                number_to_string(number_value.as_double())
            };

            return Ok(cx.alloc_string(&str)?.as_value());
        }

        // Shortest round-tripping representation in an arbitrary radix (radix != 10).
        // The sign is applied here; the helper only handles a finite positive value.
        let number = number_value.as_number();
        let is_negative = number.is_sign_negative();
        let magnitude = if is_negative { -number } else { number };

        let mut str = float_to_radix_string(magnitude, radix as u32);
        if is_negative {
            str.insert(0, '-');
        }

        Ok(cx.alloc_string(&str)?.as_value())
    }

    runtime_fn! {
    /// Number.prototype.valueOf (https://tc39.es/ecma262/#sec-number.prototype.valueof)
    fn value_of(cx, this_value, _) {
        let number_value = this_number_value(cx, this_value, "valueOf")?;
        Ok(number_value.to_handle(cx))
    }}
}

/// Character values that are used for each digit. May be a digit or letter e.g. `1` or `a`.
const DIGITS_OR_LETTERS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";

fn this_number_value(
    cx: Context,
    value_handle: Handle<Value>,
    method_name: &str,
) -> EvalResult<Value> {
    let value = *value_handle;
    if value.is_number() {
        return Ok(value);
    }

    if let Some(number_object) = value.as_opt::<NumberObject>() {
        let number_f64 = number_object.number_data();
        return Ok(Value::number(number_f64));
    }

    type_error(cx, &format!("Number.prototype.{method_name} must be called on a number"))
}

/// Decompose an f64 to its exponent and mantissa, where the mantissa is rounded to exactly the
/// specified precision (aka number of digits).
fn to_exponent_and_mantissa(number: f64, precision: usize) -> (i32, String) {
    let mut exponent;

    // We cannot perform floating point math to find exponent and mantissa due to the
    // imprecision of floating point numbers. Instead, we first convert the number to a
    // string and then perform numeric calculations on the string itself.

    // We need to make sure there are at least 100 significant digits written to the string
    // so that no rounding is performed. For numbers < 1 this means we need to find the
    // log10 to account for leading zeros, that way we get 100 significant non-zero digits.
    let format_precision = if number < 1.0 {
        -(number.log10().floor()) as usize + 101
    } else {
        101
    };

    let mut number_string = format!("{number:.format_precision$}");

    // Find the exponent of the number. For numbers >= 1 find the number of digits before
    // the decimal point. For numbers < 1 find the number of leading zeros after the decimal
    // point. This algorithm fails if number == 0, but this case is handled above.
    let decimal_point_index = number_string.find('.').unwrap();

    if number >= 1.0 {
        exponent = decimal_point_index as i32 - 1;

        // Remove the decimal point, leaving only significant digits
        number_string.remove(decimal_point_index);
    } else {
        let num_leading_zeros = number_string[decimal_point_index + 1..]
            .find(|digit| digit != '0')
            .unwrap();
        exponent = -(num_leading_zeros as i32) - 1;

        // Remove all digits before the first significant (non-zero) digit
        number_string = number_string[decimal_point_index + 1 + num_leading_zeros..].to_owned();
    };

    // Round to the correct precision, manually carrying upwards through digits if necessary
    let remaining_digits = number_string.split_off(precision);
    let mut carry = remaining_digits.chars().next().unwrap() >= '5';

    let mut number_bytes = number_string.into_bytes();
    for digit in number_bytes.iter_mut().rev() {
        if !carry {
            break;
        }

        if *digit == b'9' {
            *digit = b'0';
            carry = true;
        } else {
            *digit += 1;
            carry = false;
        }
    }

    // If we still need to carry at the end of the string, we need to add a leading one
    // then adjust the exponent.
    if carry {
        number_bytes.insert(0, b'1');
        number_bytes.pop();
        exponent += 1;
    }

    // Digits string is used as the mantissa
    let mantissa = String::from_utf8(number_bytes).unwrap();

    (exponent, mantissa)
}

/// Returns the shortest round-tripping representation of `value` in `radix` (2..=36),
/// formatted positionally per ECMA-262 `Number::toString` step 6 (radix != 10 never uses
/// exponential notation).
///
/// Preconditions (checked in debug builds): `value` is finite and strictly positive,
/// and `radix` is in 2..=36. The caller handles NaN, zero, Infinity, the sign, and radix 10.
///
/// Algorithm: Burger & Dybvig, "Printing Floating-Point Numbers Quickly and Accurately"
/// (PLDI 1996), Figure 1, generalized to an arbitrary output radix; based on the free-format
/// algorithm of Steele & White, "How to Print Floating-Point Numbers Accurately" (PLDI 1990).
fn float_to_radix_string(value: f64, radix: u32) -> String {
    debug_assert!(value.is_finite() && value > 0.0);
    debug_assert!((2..=36).contains(&radix));
    let b = radix;

    // Step 1: exact decomposition value = m * 2^q (m < 2^53, q >= -1074).
    let bits = value.to_bits();
    let biased_exp = ((bits >> 52) & 0x7ff) as i32;
    let frac_bits = bits & ((1u64 << 52) - 1);
    let (m, q): (u64, i32) = if biased_exp == 0 {
        (frac_bits, -1074)
    } else {
        (frac_bits | (1u64 << 52), biased_exp - 1075)
    };
    // Ties-to-even: the boundary value is included in the rounding interval iff the
    // significand is even.
    let inclusive = (m & 1) == 0;

    // Step 2: Burger-Dybvig initial state with r/s = value, mp/s = g+ and mm/s = g-
    // (the half-gaps to the neighbours).
    let pow2 = |x: u64, e: i32| -> BigUint { BigUint::from(x) << (e as usize) };
    let (mut r, mut s, mut mp, mut mm) = if q >= 0 {
        if m != (1u64 << 52) {
            (pow2(2 * m, q), BigUint::from(2u32), pow2(1, q), pow2(1, q))
        } else {
            (pow2(4 * m, q), BigUint::from(4u32), pow2(2, q), pow2(1, q))
        }
    } else if q == -1074 || m != (1u64 << 52) {
        (BigUint::from(2 * m), pow2(2, -q), BigUint::from(1u32), BigUint::from(1u32))
    } else {
        (BigUint::from(4 * m), pow2(4, -q), BigUint::from(2u32), BigUint::from(1u32))
    };

    // Step 3: choose the output exponent `exp` so that value = 0.d1 d2 ... * radix^exp.
    // floor(log2(value)):
    let e2 = q + 63 - m.leading_zeros() as i32;
    // Conservative estimate. The fixup loop below only ever increases `exp`, so an
    // estimate that is a little too small is corrected. `- 2` absorbs floating point error.
    let mut exp = ((e2 as f64) * core::f64::consts::LN_2 / (b as f64).ln()).floor() as i32 - 2;
    // Scale by radix^exp (not 2^exp): the fixup loop below and digit generation both work in
    // base `radix`, so the initial scaling must use the same base.
    let base = BigUint::from(b);
    if exp >= 0 {
        s *= &base.pow(exp as u32);
    } else {
        let scale = base.pow((-exp) as u32);
        r *= &scale;
        mp *= &scale;
        mm *= &scale;
    }
    // Ensure the whole rounding interval lies strictly below radix^exp.
    loop {
        let upper = &r + &mp;
        if upper > s || (inclusive && upper == s) {
            s *= b;
            exp += 1;
        } else {
            break;
        }
    }

    // Step 4: generate digits left to right, stopping at the shortest prefix whose
    // truncated or incremented value lies in the rounding interval.
    let mut digits: Vec<u8> = Vec::with_capacity(64);
    loop {
        r *= b;
        mp *= b;
        mm *= b;
        let d = &r / &s; // 0 <= d < radix
        let rem = &r % &s;
        let low = &rem < &mm || (inclusive && rem == mm);
        let high = {
            let upper = &rem + &mp;
            upper > s || (inclusive && upper == s)
        };
        if !low && !high {
            digits.push(d.to_u32().unwrap() as u8);
            r = rem;
            continue;
        }
        let mut d = d.to_u32().unwrap();
        if low && high {
            // Round to nearest, ties to even.
            let two_rem = &rem << 1usize;
            if two_rem > s || (two_rem == s && (d & 1) == 1) {
                d += 1;
            }
        } else if high {
            d += 1;
        }
        // The algorithm guarantees that the last digit never carries (d < radix).
        debug_assert!(d < b);
        digits.push(d as u8);
        break;
    }
    debug_assert!(digits[0] != 0);

    // Step 5: format per ECMA-262 Number::toString step 6 (radix != 10: positional only).
    let k = digits.len() as i32; // number of significant digits (spec's k)
    let n = exp; // exponent (spec's n)
    let mut out = String::with_capacity(digits.len() + 8);
    if n >= k {
        for &d in &digits {
            out.push(DIGITS_OR_LETTERS[d as usize] as char);
        }
        for _ in 0..(n - k) {
            out.push('0');
        }
    } else if n > 0 {
        for (i, &d) in digits.iter().enumerate() {
            if i as i32 == n {
                out.push('.');
            }
            out.push(DIGITS_OR_LETTERS[d as usize] as char);
        }
    } else {
        out.push_str("0.");
        for _ in 0..(-n) {
            out.push('0');
        }
        for &d in &digits {
            out.push(DIGITS_OR_LETTERS[d as usize] as char);
        }
    }
    out
}
