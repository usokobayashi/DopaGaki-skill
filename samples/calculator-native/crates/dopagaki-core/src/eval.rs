//! Expression evaluation: a port of the mockup's JS `tokenize` / `evaluate`.
//!
//! Precedence: `^` (right-associative) > `*` `/` > `+` `-`.
//! All arithmetic goes through the exact decimal layer, so a confirmed
//! value never differs from the mockup.

use crate::dec::{division_repeats, Dec};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Num(String),
    Op(char),
}

/// Port of JS `tokenize`. Numbers may carry a leading '-' where a number is
/// expected (start of expression or right after an operator).
pub fn tokenize(expr: &str) -> Vec<Token> {
    let chars: Vec<char> = expr.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    let mut expect_num = true;
    while i < chars.len() {
        if expect_num {
            let mut j = i;
            if j < chars.len() && chars[j] == '-' {
                j += 1;
            }
            while j < chars.len() && (chars[j].is_ascii_digit() || chars[j] == '.') {
                j += 1;
            }
            toks.push(Token::Num(chars[i..j].iter().collect()));
            i = j;
            expect_num = false;
        } else {
            toks.push(Token::Op(chars[i]));
            i += 1;
            expect_num = true;
        }
    }
    toks
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvalOutcome {
    /// Confirmed value as a decimal string (same format as JS `dStr`).
    pub value: String,
    /// True when an intermediate division did not terminate (1/3 etc.).
    pub repeating: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvalError {
    /// Empty or malformed expression, or a failed power.
    Invalid,
    /// Division by zero occurred.
    DivByZero,
}

/// Port of JS `evaluate`. A trailing operator is dropped, as in JS.
pub fn evaluate(expr: &str) -> Result<EvalOutcome, EvalError> {
    let mut toks = tokenize(expr);
    if matches!(toks.last(), Some(Token::Op(_))) {
        toks.pop();
    }
    if toks.is_empty() {
        return Err(EvalError::Invalid);
    }
    let first = match &toks[0] {
        Token::Num(v) => Dec::parse(v),
        Token::Op(_) => return Err(EvalError::Invalid),
    };
    let mut vals: Vec<Dec> = vec![first];
    let mut ops: Vec<char> = Vec::new();
    let mut i = 1;
    while i < toks.len() {
        match (&toks[i], toks.get(i + 1)) {
            (Token::Op(op), Some(Token::Num(v))) => {
                ops.push(*op);
                vals.push(Dec::parse(v));
            }
            _ => return Err(EvalError::Invalid),
        }
        i += 2;
    }

    // ^ first (binds tighter than * /, right-associative: fold right to left).
    let mut pi = ops.len() as isize - 1;
    while pi >= 0 {
        if ops[pi as usize] == '^' {
            let idx = pi as usize;
            let pr = vals[idx].pow(&vals[idx + 1]).ok_or(EvalError::Invalid)?;
            vals.splice(idx..idx + 2, [pr]);
            ops.remove(idx);
        }
        pi -= 1;
    }

    // Then * and /, left to right.
    let mut v2: Vec<Dec> = vec![vals[0].clone()];
    let mut o2: Vec<char> = Vec::new();
    let mut repeating = false;
    for k in 0..ops.len() {
        let op = ops[k];
        if op == '*' || op == '/' {
            let a = v2.pop().unwrap();
            let is_div = op == '/';
            if is_div && division_repeats(&a, &vals[k + 1]) {
                repeating = true;
            }
            let r = if is_div {
                a.div(&vals[k + 1]).ok_or(EvalError::DivByZero)?
            } else {
                a.mul(&vals[k + 1])
            };
            v2.push(r);
        } else {
            o2.push(op);
            v2.push(vals[k + 1].clone());
        }
    }

    // Finally + and -, left to right.
    let mut acc = v2[0].clone();
    for m in 0..o2.len() {
        acc = acc.add(&v2[m + 1], o2[m] == '-');
    }
    Ok(EvalOutcome { value: acc.to_string_dec(), repeating })
}

/// The last "operator + right operand" of an expression — the material for
/// constant calculation (pressing `=` again repeats it). Port of the JS
/// `setConstFrom` extraction.
pub fn last_op_operand(expr: &str) -> Option<(char, String)> {
    let toks = tokenize(expr);
    if toks.len() >= 3 {
        if let (Token::Op(op), Token::Num(v)) = (&toks[toks.len() - 2], &toks[toks.len() - 1]) {
            return Some((*op, v.clone()));
        }
    }
    None
}

/// One step of the ×/÷ repeat display plan, mirroring the mockup's
/// `dStr(dMul(base, hits))` / `dStr(base + delta * hits)` intermediate
/// values. These are process values only; the confirmed final value always
/// comes from `evaluate`.
pub fn repeat_step_mul(base: &Dec, hits: u32) -> String {
    base.mul(&Dec::parse(&hits.to_string())).to_string_dec()
}

pub fn repeat_step_add(base: &Dec, delta: &Dec, hits: u32) -> String {
    base.add(&delta.mul(&Dec::parse(&hits.to_string())), false).to_string_dec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(e: &str) -> String {
        evaluate(e).unwrap().value
    }

    #[test]
    fn representative_cases_match_mockup() {
        // The classic exactness case.
        assert_eq!(ev("0.1+0.2"), "0.3");
        // ^ binds tighter than * and is right-associative: 2^(3^2) = 512.
        assert_eq!(ev("2^3^2"), "512");
        assert_eq!(ev("2^3"), "8");
        assert_eq!(ev("2*3^2"), "18");
        // * / before + -.
        assert_eq!(ev("2+3*4"), "14");
        assert_eq!(ev("2*3+4"), "10");
        assert_eq!(ev("10-4-3"), "3");
        assert_eq!(ev("2+3+4"), "9");
        // Division: 12-digit rounding, repeating flag.
        let r = evaluate("1/3").unwrap();
        assert_eq!(r.value, "0.333333333333");
        assert!(r.repeating);
        let r = evaluate("10/4").unwrap();
        assert_eq!(r.value, "2.5");
        assert!(!r.repeating);
        // Trailing operator is dropped.
        assert_eq!(ev("5+"), "5");
        // Negative literals.
        assert_eq!(ev("-5+3"), "-2");
        assert_eq!(ev("5*-3"), "-15");
        // Fractional exponent.
        assert_eq!(ev("9^0.5"), "3");
    }

    #[test]
    fn errors_match_mockup() {
        assert_eq!(evaluate(""), Err(EvalError::Invalid));
        assert_eq!(evaluate("1/0"), Err(EvalError::DivByZero));
        assert_eq!(evaluate("1+2/0"), Err(EvalError::DivByZero));
        // 0 to a negative power fails like JS (dPow -> dDiv by zero -> null).
        assert_eq!(evaluate("0^-1"), Err(EvalError::Invalid));
    }

    #[test]
    fn constant_calc_material() {
        assert_eq!(last_op_operand("5+3"), Some(('+', "3".to_string())));
        assert_eq!(last_op_operand("2*3^2"), Some(('^', "2".to_string())));
        assert_eq!(last_op_operand("42"), None);
        // Repeated '=' applies the stored op: 5+3 = 8, then 8+3 = 11.
        let first = ev("5+3");
        assert_eq!(first, "8");
        let (op, rhs) = last_op_operand("5+3").unwrap();
        assert_eq!(ev(&format!("{first}{op}{rhs}")), "11");
    }

    #[test]
    fn repeat_plan_values_for_5x5() {
        // 5*5 builds up 5, 10, 15, 20, 25 by repeated addition of 5.
        let base = Dec::parse("0");
        let delta = Dec::parse("5");
        let steps: Vec<String> = (1..=5).map(|h| repeat_step_add(&base, &delta, h)).collect();
        assert_eq!(steps, vec!["5", "10", "15", "20", "25"]);
        // And the confirmed value from evaluate agrees with the last step.
        assert_eq!(ev("5*5"), "25");
        // Division counts down: 100/10 -> 90, 80, ..., 0 in -10 steps.
        let base = Dec::parse("100");
        let delta = Dec::parse("-10");
        let steps: Vec<String> = (1..=10).map(|h| repeat_step_add(&base, &delta, h)).collect();
        assert_eq!(steps.last().unwrap(), "0");
        assert_eq!(steps[0], "90");
    }
}
