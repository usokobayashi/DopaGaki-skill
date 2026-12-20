//! Minimal signed arbitrary-precision integer.
//!
//! The mockup's calculation core uses JavaScript `BigInt`. Sizes here stay
//! small (the decimal layer guards mantissas at 300 digits), so a simple
//! base-1e9 limb representation with schoolbook algorithms is plenty and
//! keeps the crate dependency-free.
//!
//! Representation invariant: `mag` is little-endian base-1e9 limbs with no
//! trailing zero limbs; zero is always `neg == false, mag == []`.

use std::cmp::Ordering;

const BASE: u64 = 1_000_000_000;
const BASE_DIGITS: usize = 9;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigInt {
    neg: bool,
    mag: Vec<u32>,
}

impl BigInt {
    pub fn zero() -> Self {
        BigInt { neg: false, mag: Vec::new() }
    }

    pub fn from_i64(v: i64) -> Self {
        if v == 0 {
            return Self::zero();
        }
        let neg = v < 0;
        let mut x = v.unsigned_abs();
        let mut mag = Vec::new();
        while x > 0 {
            mag.push((x % BASE) as u32);
            x /= BASE;
        }
        BigInt { neg, mag }
    }

    /// Build from a string of ASCII decimal digits (no sign).
    pub fn from_digits(digits: &str) -> Self {
        let bytes = digits.as_bytes();
        let mut mag = Vec::with_capacity(bytes.len() / BASE_DIGITS + 1);
        let mut end = bytes.len();
        while end > 0 {
            let start = end.saturating_sub(BASE_DIGITS);
            let chunk: u32 = digits[start..end].parse().unwrap_or(0);
            mag.push(chunk);
            end = start;
        }
        let mut r = BigInt { neg: false, mag };
        r.normalize();
        r
    }

    fn normalize(&mut self) {
        while self.mag.last() == Some(&0) {
            self.mag.pop();
        }
        if self.mag.is_empty() {
            self.neg = false;
        }
    }

    pub fn is_zero(&self) -> bool {
        self.mag.is_empty()
    }

    pub fn is_negative(&self) -> bool {
        self.neg
    }

    pub fn negated(&self) -> Self {
        if self.is_zero() {
            Self::zero()
        } else {
            BigInt { neg: !self.neg, mag: self.mag.clone() }
        }
    }

    pub fn abs(&self) -> Self {
        BigInt { neg: false, mag: self.mag.clone() }
    }

    /// Decimal digit count of the absolute value (0 has 1 digit, like JS).
    pub fn num_digits(&self) -> usize {
        if self.mag.is_empty() {
            return 1;
        }
        let top = self.mag[self.mag.len() - 1];
        let top_digits = if top == 0 { 1 } else { (top as f64).log10() as usize + 1 };
        // Guard against float error on exact powers of ten.
        let mut d = top_digits;
        let mut p: u32 = 1;
        for _ in 1..d {
            p *= 10;
        }
        if top < p {
            d -= 1;
        } else if top >= p * 10 {
            d += 1;
        }
        (self.mag.len() - 1) * BASE_DIGITS + d
    }

    /// Length of JS `m.toString()` for this value (includes '-' when negative).
    /// The mockup's dPow overflow guard uses exactly this measure.
    pub fn js_string_len(&self) -> usize {
        self.num_digits() + if self.neg { 1 } else { 0 }
    }

    fn cmp_mag(a: &[u32], b: &[u32]) -> Ordering {
        if a.len() != b.len() {
            return a.len().cmp(&b.len());
        }
        for i in (0..a.len()).rev() {
            if a[i] != b[i] {
                return a[i].cmp(&b[i]);
            }
        }
        Ordering::Equal
    }

    fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let mut out = Vec::with_capacity(a.len().max(b.len()) + 1);
        let mut carry: u64 = 0;
        for i in 0..a.len().max(b.len()) {
            let x = *a.get(i).unwrap_or(&0) as u64 + *b.get(i).unwrap_or(&0) as u64 + carry;
            out.push((x % BASE) as u32);
            carry = x / BASE;
        }
        if carry > 0 {
            out.push(carry as u32);
        }
        out
    }

    /// Requires a >= b (magnitudes).
    fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let mut out = Vec::with_capacity(a.len());
        let mut borrow: i64 = 0;
        for i in 0..a.len() {
            let mut x = a[i] as i64 - *b.get(i).unwrap_or(&0) as i64 - borrow;
            if x < 0 {
                x += BASE as i64;
                borrow = 1;
            } else {
                borrow = 0;
            }
            out.push(x as u32);
        }
        let mut r = BigInt { neg: false, mag: out };
        r.normalize();
        r.mag
    }

    pub fn cmp(&self, other: &Self) -> Ordering {
        match (self.neg, other.neg) {
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
        let ord = Self::cmp_mag(&self.mag, &other.mag);
        if self.neg { ord.reverse() } else { ord }
    }

    pub fn add(&self, other: &Self) -> Self {
        if self.neg == other.neg {
            let mut r = BigInt { neg: self.neg, mag: Self::add_mag(&self.mag, &other.mag) };
            r.normalize();
            r
        } else {
            match Self::cmp_mag(&self.mag, &other.mag) {
                Ordering::Equal => Self::zero(),
                Ordering::Greater => {
                    let mut r = BigInt { neg: self.neg, mag: Self::sub_mag(&self.mag, &other.mag) };
                    r.normalize();
                    r
                }
                Ordering::Less => {
                    let mut r = BigInt { neg: other.neg, mag: Self::sub_mag(&other.mag, &self.mag) };
                    r.normalize();
                    r
                }
            }
        }
    }

    pub fn sub(&self, other: &Self) -> Self {
        self.add(&other.negated())
    }

    pub fn mul(&self, other: &Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Self::zero();
        }
        let mut out = vec![0u32; self.mag.len() + other.mag.len()];
        for (i, &ai) in self.mag.iter().enumerate() {
            let mut carry: u64 = 0;
            for (j, &bj) in other.mag.iter().enumerate() {
                let idx = i + j;
                let x = out[idx] as u64 + ai as u64 * bj as u64 + carry;
                out[idx] = (x % BASE) as u32;
                carry = x / BASE;
            }
            let mut idx = i + other.mag.len();
            while carry > 0 {
                let x = out[idx] as u64 + carry;
                out[idx] = (x % BASE) as u32;
                carry = x / BASE;
                idx += 1;
            }
        }
        let mut r = BigInt { neg: self.neg != other.neg, mag: out };
        r.normalize();
        r
    }

    /// Multiply by a small positive factor (used for 10^k and gcd helpers).
    pub fn mul_small(&self, k: u32) -> Self {
        if k == 0 || self.is_zero() {
            return Self::zero();
        }
        let mut out = Vec::with_capacity(self.mag.len() + 2);
        let mut carry: u64 = 0;
        for &limb in &self.mag {
            let x = limb as u64 * k as u64 + carry;
            out.push((x % BASE) as u32);
            carry = x / BASE;
        }
        while carry > 0 {
            out.push((carry % BASE) as u32);
            carry /= BASE;
        }
        let mut r = BigInt { neg: self.neg, mag: out };
        r.normalize();
        r
    }

    /// Divide by a small positive divisor; returns (quotient, remainder).
    pub fn divmod_small(&self, k: u32) -> (Self, u32) {
        assert!(k > 0);
        let mut out = vec![0u32; self.mag.len()];
        let mut rem: u64 = 0;
        for i in (0..self.mag.len()).rev() {
            let cur = rem * BASE + self.mag[i] as u64;
            out[i] = (cur / k as u64) as u32;
            rem = cur % k as u64;
        }
        let mut q = BigInt { neg: self.neg, mag: out };
        q.normalize();
        (q, rem as u32)
    }

    pub fn rem_small(&self, k: u32) -> u32 {
        let mut rem: u64 = 0;
        for i in (0..self.mag.len()).rev() {
            rem = (rem * BASE + self.mag[i] as u64) % k as u64;
        }
        rem as u32
    }

    pub fn pow10(k: usize) -> Self {
        if k == 0 {
            return Self::from_i64(1);
        }
        let limbs = k / BASE_DIGITS;
        let rem = k % BASE_DIGITS;
        let mut mag = vec![0u32; limbs];
        let mut v: u32 = 1;
        for _ in 0..rem {
            v *= 10;
        }
        mag.push(v);
        BigInt { neg: false, mag }
    }

    pub fn mul_pow10(&self, k: usize) -> Self {
        if self.is_zero() || k == 0 {
            return self.clone();
        }
        self.mul(&Self::pow10(k))
    }

    /// Truncating division (JS BigInt `/` semantics): returns (quotient, remainder)
    /// where the quotient rounds toward zero and the remainder takes the
    /// dividend's sign.
    pub fn divmod(&self, other: &Self) -> (Self, Self) {
        assert!(!other.is_zero(), "BigInt division by zero");
        if Self::cmp_mag(&self.mag, &other.mag) == Ordering::Less {
            return (Self::zero(), self.clone());
        }
        // Long division in base 1e9, one limb at a time.
        let mut quotient = vec![0u32; self.mag.len() - other.mag.len() + 1];
        let mut rem: Vec<u32> = Vec::new();
        for i in (0..self.mag.len()).rev() {
            // rem = rem * BASE + self.mag[i]
            rem.insert(0, self.mag[i]);
            let mut r = BigInt { neg: false, mag: rem.clone() };
            r.normalize();
            rem.clone_from(&r.mag);
            // Binary search the largest digit d with other.mag * d <= rem.
            let mut lo: u64 = 0;
            let mut hi: u64 = BASE - 1;
            while lo < hi {
                let mid = (lo + hi + 1) / 2;
                let prod = other.mul_small(mid as u32);
                if Self::cmp_mag(&prod.mag, &rem) != Ordering::Greater {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            let d = lo as u32;
            if d > 0 {
                let prod = other.mul_small(d);
                rem = Self::sub_mag(&rem, &prod.mag);
            }
            // The digit found after bringing down limb i is the quotient's
            // coefficient of BASE^i. Positions above the quotient length
            // always get d == 0 (the remainder is still below the divisor).
            if i < quotient.len() {
                quotient[i] = d;
            } else {
                debug_assert_eq!(d, 0);
            }
        }
        let mut q = BigInt { neg: self.neg != other.neg, mag: quotient };
        q.normalize();
        let mut r = BigInt { neg: self.neg, mag: rem };
        r.normalize();
        (q, r)
    }

    /// Floor square root of a non-negative value (Newton's method).
    /// Returns `None` for negative input. The start value 10^ceil(d/2)
    /// is never below the true root, so the iteration decreases monotonically.
    pub fn isqrt(&self) -> Option<Self> {
        if self.neg {
            return None;
        }
        if self.cmp(&Self::from_i64(2)) == Ordering::Less {
            return Some(self.clone());
        }
        let mut x = Self::pow10(self.num_digits().div_ceil(2));
        loop {
            let y = x.add(&self.divmod(&x).0).divmod_small(2).0;
            if y.cmp(&x) != Ordering::Less {
                return Some(x);
            }
            x = y;
        }
    }

    pub fn rem(&self, other: &Self) -> Self {
        self.divmod(other).1
    }

    pub fn to_f64(&self) -> f64 {
        let mut v: f64 = 0.0;
        for i in (0..self.mag.len()).rev() {
            v = v * BASE as f64 + self.mag[i] as f64;
        }
        if self.neg { -v } else { v }
    }

    /// Value as i64 if it fits (used for the ^ exponent range check).
    pub fn to_i64(&self) -> Option<i64> {
        if self.mag.len() > 3 {
            return None;
        }
        let v = self.abs().to_f64();
        if v > i64::MAX as f64 {
            return None;
        }
        let mut x: i64 = 0;
        for i in (0..self.mag.len()).rev() {
            x = x * BASE as i64 + self.mag[i] as i64;
        }
        Some(if self.neg { -x } else { x })
    }

    pub fn to_decimal_string(&self) -> String {
        if self.mag.is_empty() {
            return "0".to_string();
        }
        let mut s = String::new();
        if self.neg {
            s.push('-');
        }
        s.push_str(&self.mag[self.mag.len() - 1].to_string());
        for i in (0..self.mag.len() - 1).rev() {
            s.push_str(&format!("{:09}", self.mag[i]));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bi(s: &str) -> BigInt {
        let (neg, digits) = if let Some(rest) = s.strip_prefix('-') {
            (true, rest)
        } else {
            (false, s)
        };
        let mut v = BigInt::from_digits(digits);
        if neg && !v.is_zero() {
            v = v.negated();
        }
        v
    }

    #[test]
    fn add_sub_mul() {
        assert_eq!(bi("999999999999999999999").add(&bi("1")).to_decimal_string(), "1000000000000000000000");
        assert_eq!(bi("1000000000000000000000").sub(&bi("1")).to_decimal_string(), "999999999999999999999");
        assert_eq!(bi("-5").add(&bi("3")).to_decimal_string(), "-2");
        assert_eq!(bi("5").add(&bi("-7")).to_decimal_string(), "-2");
        assert_eq!(bi("123456789").mul(&bi("987654321")).to_decimal_string(), "121932631112635269");
        assert_eq!(bi("-12").mul(&bi("-12")).to_decimal_string(), "144");
    }

    #[test]
    fn divmod_truncates_toward_zero() {
        let (q, r) = bi("-7").divmod(&bi("2"));
        assert_eq!(q.to_decimal_string(), "-3");
        assert_eq!(r.to_decimal_string(), "-1");
        let (q, r) = bi("7").divmod(&bi("-2"));
        assert_eq!(q.to_decimal_string(), "-3");
        assert_eq!(r.to_decimal_string(), "1");
        let (q, r) = bi("1000000000000000000000000").divmod(&bi("7"));
        assert_eq!(q.to_decimal_string(), "142857142857142857142857");
        assert_eq!(r.to_decimal_string(), "1");
        // Large / large.
        let (q, r) = bi("121932631112635269").divmod(&bi("987654321"));
        assert_eq!(q.to_decimal_string(), "123456789");
        assert_eq!(r.to_decimal_string(), "0");
        // Multi-limb divisors (>= 1e9): the quotient digit position used to
        // be shifted by (divisor limbs - 1), so these came out wrong.
        let (q, r) = bi("121932631112635269").divmod(&bi("123456789"));
        assert_eq!(q.to_decimal_string(), "987654321");
        assert_eq!(r.to_decimal_string(), "0");
        let (q, r) = bi("1000000000000000000000000").divmod(&bi("1234567890"));
        assert_eq!(q.to_decimal_string(), "810000007371000");
        assert_eq!(r.to_decimal_string(), "82810000");
        let (q, r) = bi("123456789012000000000000").divmod(&bi("987654321098"));
        assert_eq!(q.to_decimal_string(), "124999998860");
        assert_eq!(r.to_decimal_string(), "675926051720");
    }

    #[test]
    fn isqrt_floor() {
        assert_eq!(bi("0").isqrt().unwrap().to_decimal_string(), "0");
        assert_eq!(bi("1").isqrt().unwrap().to_decimal_string(), "1");
        assert_eq!(bi("8").isqrt().unwrap().to_decimal_string(), "2");
        assert_eq!(bi("9").isqrt().unwrap().to_decimal_string(), "3");
        assert_eq!(bi("900000000000000000000000000").isqrt().unwrap().to_decimal_string(), "30000000000000");
        assert!(bi("-4").isqrt().is_none());
    }

    #[test]
    fn pow10_and_digits() {
        assert_eq!(BigInt::pow10(0).to_decimal_string(), "1");
        assert_eq!(BigInt::pow10(12).to_decimal_string(), "1000000000000");
        assert_eq!(bi("1000").num_digits(), 4);
        assert_eq!(bi("999").num_digits(), 3);
        assert_eq!(bi("0").num_digits(), 1);
        assert_eq!(bi("-123").js_string_len(), 4);
    }
}
