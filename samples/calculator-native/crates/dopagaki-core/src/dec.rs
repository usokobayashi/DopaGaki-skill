//! Exact decimal arithmetic: a direct port of the mockup's JS decimal layer
//! (`dParse` / `dNorm` / `dAdd` / `dMul` / `dDiv` / `dPow`).
//!
//! A `Dec` is `{ m, s }` = m × 10^-s with an arbitrary-precision mantissa,
//! exactly like the JS `{ m: BigInt, s }`. Normalization keeps at most 12
//! fractional digits (round half away from zero) and strips trailing zeros,
//! so results match the mockup bit-for-bit as decimal strings.

use crate::bigint::BigInt;
use std::cmp::Ordering;

/// Maximum fractional digits kept by normalization (JS: `P = 12`, `s > 12`).
pub const MAX_SCALE: i32 = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dec {
    pub m: BigInt,
    pub s: i32,
}

impl Dec {
    pub fn zero() -> Self {
        Dec { m: BigInt::zero(), s: 0 }
    }

    pub fn one() -> Self {
        Dec { m: BigInt::from_i64(1), s: 0 }
    }

    /// Port of JS `dParse`. Accepts forms like "-12.34", "0.5", "7", "-.5"
    /// (the tokenizer can hand over a leading '-'), and "" treated as "0"
    /// for the integer part, mirroring `parts[0] || "0"`.
    pub fn parse(text: &str) -> Dec {
        let (neg, body) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (ip, fp) = match body.split_once('.') {
            Some((a, b)) => (a, b),
            None => (body, ""),
        };
        let ip = if ip.is_empty() { "0" } else { ip };
        let digits = format!("{ip}{fp}");
        let mut m = BigInt::from_digits(&digits);
        if neg && !m.is_zero() {
            m = m.negated();
        }
        Dec { m, s: fp.len() as i32 }
    }

    /// Port of JS `dNorm`.
    pub fn norm(self) -> Dec {
        let Dec { mut m, mut s } = self;
        if m.is_zero() {
            return Dec::zero();
        }
        if s > MAX_SCALE {
            let drop = (s - MAX_SCALE) as usize;
            let div = BigInt::pow10(drop);
            let (mut q, r) = m.divmod(&div);
            let ar = r.abs();
            // if (ar * 2 >= div) q += sign(m)
            if ar.mul_small(2).cmp(&div) != Ordering::Less {
                q = if m.is_negative() {
                    q.sub(&BigInt::from_i64(1))
                } else {
                    q.add(&BigInt::from_i64(1))
                };
            }
            m = q;
            s = MAX_SCALE;
        }
        while s > 0 && m.rem_small(10) == 0 {
            m = m.divmod_small(10).0;
            s -= 1;
        }
        Dec { m, s }
    }

    fn align(a: &Dec, b: &Dec) -> (BigInt, BigInt, i32) {
        let s = a.s.max(b.s);
        (
            a.m.mul_pow10((s - a.s) as usize),
            b.m.mul_pow10((s - b.s) as usize),
            s,
        )
    }

    /// Port of JS `dAdd(a, b, sub)`.
    pub fn add(&self, other: &Dec, sub: bool) -> Dec {
        let (am, bm, s) = Self::align(self, other);
        let m = if sub { am.sub(&bm) } else { am.add(&bm) };
        Dec { m, s }.norm()
    }

    /// Port of JS `dMul`.
    pub fn mul(&self, other: &Dec) -> Dec {
        Dec { m: self.m.mul(&other.m), s: self.s + other.s }.norm()
    }

    /// Port of JS `dDiv`. Returns `None` on division by zero (JS: `null`).
    pub fn div(&self, other: &Dec) -> Option<Dec> {
        if other.m.is_zero() {
            return None;
        }
        let p = MAX_SCALE;
        let num = self.m.mul_pow10((other.s + p) as usize);
        let den = other.m.mul_pow10(self.s as usize);
        let (mut q, r) = num.divmod(&den);
        let ar = r.abs();
        let ad = den.abs();
        if ar.mul_small(2).cmp(&ad) != Ordering::Less {
            let sign_differs = num.is_negative() != den.is_negative();
            q = if sign_differs {
                q.sub(&BigInt::from_i64(1))
            } else {
                q.add(&BigInt::from_i64(1))
            };
        }
        Some(Dec { m: q, s: p }.norm())
    }

    /// Port of JS `dPow`.
    ///
    /// Integer exponents are computed exactly by squaring (with the JS
    /// overflow guards: exponent within ±999, mantissa string length ≤ 300).
    /// Fractional exponents fall back to f64 `powf` and are rounded to 12
    /// significant digits through the same string conversion as JS
    /// `floatToDecStr`.
    pub fn pow(&self, other: &Dec) -> Option<Dec> {
        let bn = other.clone().norm();
        if bn.s == 0 {
            let e = bn.m.to_i64()?;
            if e > 999 || e < -999 {
                return None;
            }
            let neg_e = e < 0;
            let mut n = e.unsigned_abs();
            let mut acc = Dec::one();
            let mut base = self.clone();
            while n > 0 {
                if n & 1 == 1 {
                    acc = acc.mul(&base);
                    if acc.m.js_string_len() > 300 {
                        return None;
                    }
                }
                n >>= 1;
                if n > 0 {
                    base = base.mul(&base);
                    if base.m.js_string_len() > 300 {
                        return None;
                    }
                }
            }
            if neg_e {
                if acc.m.is_zero() {
                    return None;
                }
                return Dec::one().div(&acc);
            }
            return Some(acc);
        }
        let x: f64 = self.to_string_dec().parse().ok()?;
        let y: f64 = bn.to_string_dec().parse().ok()?;
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        let r = x.powf(y);
        if !r.is_finite() || r.abs() >= 1e15 {
            return None;
        }
        Some(Dec::parse(&float_to_dec_str(r)))
    }

    /// Exact decimal square root, rounded to 12 fractional digits (half away
    /// from zero) like every other confirmed value. Port of the mockup's
    /// `sqrtStr`. Returns `None` for negative input.
    ///
    /// The root is taken by flooring at one digit beyond the kept precision
    /// and then normalized; with that extra digit, rounding the floored value
    /// gives the same result as rounding the true root.
    pub fn sqrt(&self) -> Option<Dec> {
        let d = self.clone().norm();
        if d.m.is_negative() {
            return None;
        }
        if d.m.is_zero() {
            return Some(Dec::zero());
        }
        let t = MAX_SCALE.max((d.s + 1) / 2) + 1;
        let n = d.m.mul_pow10((2 * t - d.s) as usize);
        Some(Dec { m: n.isqrt()?, s: t }.norm())
    }

    /// Port of JS `dStr`.
    pub fn to_string_dec(&self) -> String {
        let neg = self.m.is_negative();
        let mut digits = self.m.abs().to_decimal_string();
        if self.s > 0 {
            let s = self.s as usize;
            while digits.len() < s + 1 {
                digits.insert(0, '0');
            }
            let split = digits.len() - s;
            digits.insert(split, '.');
        }
        if neg {
            format!("-{digits}")
        } else {
            digits
        }
    }

    pub fn is_zero(&self) -> bool {
        self.m.is_zero()
    }
}

fn gcd_big(a: BigInt, b: BigInt) -> BigInt {
    let mut a = a.abs();
    let mut b = b.abs();
    while !b.is_zero() {
        let t = a.rem(&b);
        a = b;
        b = t;
    }
    if a.is_zero() {
        BigInt::from_i64(1)
    } else {
        a
    }
}

/// Port of JS `divisionRepeats`: true when a/b does not terminate
/// (the reduced denominator keeps prime factors other than 2 and 5).
pub fn division_repeats(a: &Dec, b: &Dec) -> bool {
    if b.m.is_zero() || a.m.is_zero() {
        return false;
    }
    let num = a.m.mul_pow10(b.s as usize);
    let den = b.m.mul_pow10(a.s as usize);
    let mut den = den.abs();
    let g = gcd_big(num, den.clone());
    den = den.divmod(&g).0;
    while den.rem_small(2) == 0 {
        den = den.divmod_small(2).0;
    }
    while den.rem_small(5) == 0 {
        den = den.divmod_small(5).0;
    }
    den.cmp(&BigInt::from_i64(1)) != Ordering::Equal
}

/// Port of JS `floatToDecStr`: f64 → plain decimal string, 12 significant
/// digits (JS `toPrecision(12)`), no exponent notation, trailing zeros cut.
pub fn float_to_dec_str(r: f64) -> String {
    if r == 0.0 {
        return "0".to_string();
    }
    // Format with exactly 12 significant digits in scientific form, then
    // expand — same end result as JS toPrecision(12) + expansion.
    let sci = format!("{:.11e}", r.abs()); // e.g. "3.33333333333e-1"
    let (mant, exp_s) = sci.split_once('e').unwrap();
    let exp: i32 = exp_s.parse().unwrap();
    let digits: String = mant.chars().filter(|&c| c != '.').collect();
    let point = 1 + exp; // digits before the decimal point after expansion
    let mut s = if point <= 0 {
        format!("0.{}{}", "0".repeat((-point) as usize), digits)
    } else if (point as usize) >= digits.len() {
        format!("{}{}", digits, "0".repeat(point as usize - digits.len()))
    } else {
        format!("{}.{}", &digits[..point as usize], &digits[point as usize..])
    };
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if r < 0.0 {
        format!("-{s}")
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Dec {
        Dec::parse(s)
    }

    #[test]
    fn parse_and_str_roundtrip() {
        assert_eq!(d("0.30000000000000004").to_string_dec(), "0.30000000000000004");
        assert_eq!(d("-0.5").to_string_dec(), "-0.5");
        assert_eq!(d("123").to_string_dec(), "123");
        assert_eq!(d("0.001").to_string_dec(), "0.001");
    }

    #[test]
    fn add_sub_exact() {
        assert_eq!(d("0.1").add(&d("0.2"), false).to_string_dec(), "0.3");
        assert_eq!(d("0.3").add(&d("0.1"), true).to_string_dec(), "0.2");
        assert_eq!(d("1").add(&d("0.000000000001"), false).to_string_dec(), "1.000000000001");
    }

    #[test]
    fn mul_div() {
        assert_eq!(d("5").mul(&d("5")).to_string_dec(), "25");
        assert_eq!(d("0.1").mul(&d("0.2")).to_string_dec(), "0.02");
        assert_eq!(d("1").div(&d("3")).unwrap().to_string_dec(), "0.333333333333");
        assert_eq!(d("2").div(&d("3")).unwrap().to_string_dec(), "0.666666666667");
        assert_eq!(d("10").div(&d("4")).unwrap().to_string_dec(), "2.5");
        assert!(d("1").div(&d("0")).is_none());
        assert!(division_repeats(&d("1"), &d("3")));
        assert!(!division_repeats(&d("1"), &d("4")));
        assert!(!division_repeats(&d("10"), &d("2")));
    }

    #[test]
    fn pow_integer_and_fractional() {
        assert_eq!(d("2").pow(&d("10")).unwrap().to_string_dec(), "1024");
        assert_eq!(d("2").pow(&d("-2")).unwrap().to_string_dec(), "0.25");
        assert_eq!(d("9").pow(&d("0.5")).unwrap().to_string_dec(), "3");
        assert_eq!(d("2").pow(&d("0.5")).unwrap().to_string_dec(), "1.41421356237");
    }

    #[test]
    fn sqrt_exact_to_12_places() {
        let sq = |s: &str| d(s).sqrt().map(|v| v.to_string_dec());
        // Expected values from an exact decimal reference (Python decimal).
        assert_eq!(sq("2").as_deref(), Some("1.414213562373"));
        assert_eq!(sq("9").as_deref(), Some("3"));
        assert_eq!(sq("0").as_deref(), Some("0"));
        assert_eq!(sq("0.25").as_deref(), Some("0.5"));
        assert_eq!(sq("2000000").as_deref(), Some("1414.213562373095"));
        // f64 got these wrong in the low digits (999999.999998999992 etc.).
        assert_eq!(sq("999999999998").as_deref(), Some("999999.999999"));
        assert_eq!(sq("987654321987").as_deref(), Some("993807.990502692628"));
        assert_eq!(sq("99999999999.5").as_deref(), Some("316227.766016047364"));
        assert_eq!(sq("0.000000000002").as_deref(), Some("0.000001414214"));
        assert_eq!(sq("-4"), None);
    }

    #[test]
    fn float_str() {
        assert_eq!(float_to_dec_str(0.0), "0");
        assert_eq!(float_to_dec_str(1e-7), "0.0000001");
        assert_eq!(float_to_dec_str(123456789.0), "123456789");
        assert_eq!(float_to_dec_str(-2.5), "-2.5");
    }
}
