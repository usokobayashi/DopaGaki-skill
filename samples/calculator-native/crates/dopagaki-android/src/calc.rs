//! Calculator input state: a faithful port of the mockup's key handling
//! (`pressDigit` / `pressOperator` / `pressEquals` / `pressUtil` /
//! `pressSqrt` / `pressPercent`), with all arithmetic delegated to
//! `dopagaki_core`'s exact decimal layer. A confirmed value therefore
//! never differs from the mockup; only the presentation differs.
//!
//! The internal expression uses ASCII operators (`+ - * / ^`); display
//! formatting (× ÷ glyphs, thousands separators) happens here too, so the
//! renderer only ever sees final strings.

use dopagaki_core::{evaluate, last_op_operand, Dec};

/// What a key press produced, so the app layer can hook effects (phase 3
/// celebrations read this; phase 2 uses it for the pitch-stage sync).
#[derive(Clone, Debug, PartialEq)]
pub enum CalcEvent {
    /// Nothing changed (guarded input, duplicate dot, digit cap, ...).
    NoChange,
    /// The expression or display changed without a confirmed result.
    Changed,
    /// A result was confirmed by `=` (or √ applied to a result).
    Result { value: String, repeating: bool, repdigit: bool },
    /// An error state was entered (division by zero, √ of a negative).
    Error,
}

#[derive(Clone, Debug)]
pub struct HistEntry {
    pub expr: String,
    pub result: String,
    pub repeating: bool,
}

pub struct CalcState {
    /// Current input expression (ASCII operators), e.g. "12+3*4".
    pub expr: String,
    /// Last confirmed result string.
    pub result: String,
    /// The expression that produced `result` (for the sub-line display).
    pub last_expr: String,
    pub just_eval: bool,
    pub error: bool,
    pub last_repeating: bool,
    const_op: Option<(char, String)>,
    pub history: Vec<HistEntry>,
    /// Result pitch stage (0..=6), rises per confirmed result, reset by C.
    pub pitch_stage: u8,
    /// Calculations completed this session (never displayed; mockup rule).
    pub completed_count: u32,
}

const OP_CHARS: [char; 5] = ['+', '-', '*', '/', '^'];

impl CalcState {
    pub fn new() -> Self {
        CalcState {
            expr: String::new(),
            result: String::new(),
            last_expr: String::new(),
            just_eval: false,
            error: false,
            last_repeating: false,
            const_op: None,
            history: Vec::new(),
            pitch_stage: 0,
            completed_count: 0,
        }
    }

    /// A signature of everything that counts as "the value" for the
    /// breakout combo rule (the mockup's `gameValueSig`).
    pub fn value_sig(&self) -> String {
        format!("{}|{}|{}|{}", self.expr, self.result, self.just_eval, self.error)
    }

    fn seg_start(expr: &str) -> usize {
        // Byte indices are safe: the expression is ASCII by construction.
        let bytes = expr.as_bytes();
        let mut i = bytes.len();
        while i > 1 {
            i -= 1;
            if OP_CHARS.contains(&(bytes[i] as char)) {
                return i + 1;
            }
        }
        0
    }

    fn segment(&self) -> &str {
        &self.expr[Self::seg_start(&self.expr)..]
    }

    pub fn press_digit(&mut self, d: char) -> CalcEvent {
        if self.error || self.just_eval {
            // After `=` (or an error), a digit starts a new calculation;
            // this and C are the only heat/pitch reset points in the mockup
            // — pitch itself is NOT reset here (only C resets it), the
            // constant-calc material is dropped.
            self.expr = if d == '.' { "0.".to_string() } else { d.to_string() };
            self.error = false;
            self.just_eval = false;
            self.const_op = None;
            return CalcEvent::Changed;
        }
        if d == '.' {
            let seg = self.segment();
            if seg.contains('.') {
                return CalcEvent::NoChange;
            }
            if seg.is_empty() || seg == "-" {
                self.expr.push_str("0.");
            } else {
                self.expr.push('.');
            }
            return CalcEvent::Changed;
        }
        let seg = self.segment();
        let digits = seg.chars().filter(|&c| c != '-' && c != '.').count();
        if digits >= 12 {
            return CalcEvent::NoChange;
        }
        if seg == "0" {
            self.expr.pop();
            self.expr.push(d);
        } else {
            self.expr.push(d);
        }
        CalcEvent::Changed
    }

    pub fn press_operator(&mut self, op: char) -> CalcEvent {
        if self.error {
            return CalcEvent::NoChange;
        }
        if self.just_eval {
            self.expr = format!("{}{}", self.result, op);
            self.just_eval = false;
            return CalcEvent::Changed;
        }
        if self.expr.is_empty() {
            if op == '-' {
                self.expr.push('-');
                return CalcEvent::Changed;
            }
            return CalcEvent::NoChange;
        }
        if self.expr == "-" {
            return CalcEvent::NoChange;
        }
        if OP_CHARS.contains(&self.expr.chars().last().unwrap()) {
            self.expr.pop();
            self.expr.push(op);
        } else {
            self.expr.push(op);
        }
        CalcEvent::Changed
    }

    pub fn press_equals(&mut self) -> CalcEvent {
        if self.error {
            return CalcEvent::NoChange;
        }
        let is_const_repeat =
            self.just_eval && self.const_op.is_some() && !self.result.is_empty();
        if is_const_repeat {
            let (op, rhs) = self.const_op.clone().unwrap();
            self.expr = format!("{}{}{}", self.result, op, rhs);
        }
        if self.expr.is_empty() || self.expr == "-" {
            return CalcEvent::NoChange;
        }
        let e: String = {
            let t = self.expr.trim_end_matches(|c| OP_CHARS.contains(&c));
            t.to_string()
        };
        if e.is_empty() || e == "-" {
            return CalcEvent::NoChange;
        }
        match evaluate(&e) {
            Err(_) => {
                self.last_expr = e;
                self.error = true;
                self.just_eval = false;
                CalcEvent::Error
            }
            Ok(out) => {
                let was_just_eval = self.just_eval && !is_const_repeat;
                self.last_expr = e.clone();
                self.result = out.value.clone();
                self.just_eval = true;
                self.last_repeating = out.repeating;
                self.const_op = last_op_operand(&e);
                self.push_history(e, out.value.clone(), out.repeating);
                if !was_just_eval {
                    self.count_result();
                }
                CalcEvent::Result {
                    repdigit: is_repdigit(&out.value),
                    value: out.value,
                    repeating: out.repeating,
                }
            }
        }
    }

    pub fn press_clear(&mut self) -> CalcEvent {
        self.expr.clear();
        self.result.clear();
        self.last_expr.clear();
        self.just_eval = false;
        self.error = false;
        self.last_repeating = false;
        self.const_op = None;
        self.pitch_stage = 0;
        CalcEvent::Changed
    }

    pub fn press_backspace(&mut self) -> CalcEvent {
        if self.error {
            self.error = false;
            self.expr.clear();
        } else if self.just_eval {
            self.expr.clear();
            self.just_eval = false;
            self.last_expr.clear();
            self.const_op = None;
        } else {
            self.expr.pop();
        }
        CalcEvent::Changed
    }

    pub fn press_sqrt(&mut self) -> CalcEvent {
        if self.error {
            return CalcEvent::NoChange;
        }
        if self.just_eval {
            let before = self.result.clone();
            match sqrt_str(&before) {
                None => {
                    self.last_expr = format!("√({before})");
                    self.error = true;
                    self.just_eval = false;
                    CalcEvent::Error
                }
                Some(r) => {
                    self.result = r.clone();
                    self.expr = r.clone();
                    self.last_expr = format!("√({before})");
                    self.last_repeating = false;
                    self.const_op = None;
                    self.push_history(format!("√({before})"), r.clone(), false);
                    self.count_result();
                    CalcEvent::Result { value: r, repeating: false, repdigit: is_repdigit(&self.result.clone()) }
                }
            }
        } else {
            if self.expr.is_empty()
                || self.expr == "-"
                || OP_CHARS.contains(&self.expr.chars().last().unwrap())
            {
                return CalcEvent::NoChange;
            }
            let st = Self::seg_start(&self.expr);
            let seg = self.expr[st..].to_string();
            if seg.is_empty() || seg == "-" {
                return CalcEvent::NoChange;
            }
            match sqrt_str(&seg) {
                None => {
                    self.last_expr = self.expr.clone();
                    self.error = true;
                    CalcEvent::Error
                }
                Some(r) => {
                    self.expr.truncate(st);
                    self.expr.push_str(&r);
                    CalcEvent::Changed
                }
            }
        }
    }

    pub fn press_percent(&mut self) -> CalcEvent {
        if self.error {
            return CalcEvent::NoChange;
        }
        let div100 = |s: &str| -> Option<String> {
            Dec::parse(s).div(&Dec::parse("100")).map(|d| d.to_string_dec())
        };
        if self.just_eval {
            if let Some(r) = div100(&self.result.clone()) {
                self.result = r.clone();
                self.expr = r;
                self.last_repeating = false;
                self.const_op = None;
                self.count_result();
                return CalcEvent::Changed;
            }
            return CalcEvent::NoChange;
        }
        if self.expr.is_empty()
            || self.expr == "-"
            || OP_CHARS.contains(&self.expr.chars().last().unwrap())
        {
            return CalcEvent::NoChange;
        }
        let st = Self::seg_start(&self.expr);
        let seg = self.expr[st..].to_string();
        if seg.is_empty() || seg == "-" {
            return CalcEvent::NoChange;
        }
        match div100(&seg) {
            Some(r) => {
                self.expr.truncate(st);
                self.expr.push_str(&r);
                CalcEvent::Changed
            }
            None => CalcEvent::NoChange,
        }
    }

    /// Reuse a history result as fresh input (mockup history tap rule).
    pub fn reuse_result(&mut self, value: &str) {
        self.expr = value.to_string();
        self.just_eval = false;
        self.error = false;
        self.const_op = None;
    }

    /// A result came out (`=`, or √ / % applied to a result): count the
    /// calculation and raise the pitch one stage (max 6, reset only by C).
    fn count_result(&mut self) {
        self.completed_count += 1;
        self.pitch_stage = (self.pitch_stage + 1).min(6);
    }

    fn push_history(&mut self, expr: String, result: String, repeating: bool) {
        self.history.insert(0, HistEntry { expr, result, repeating });
        self.history.truncate(30);
    }

    /// The big display line (mockup `render` main line).
    pub fn value_line(&self) -> String {
        if self.error {
            return "Error".to_string();
        }
        if self.just_eval {
            let mut s = fmt_num_str(&self.result);
            if self.last_repeating {
                s.push('…');
            }
            s
        } else if self.expr.is_empty() {
            "0".to_string()
        } else {
            fmt_expr(&self.expr)
        }
    }

    /// The small line above the value (mockup `render` expression line).
    pub fn expr_line(&self) -> String {
        if (self.just_eval || self.error) && !self.last_expr.is_empty() {
            format!("{} =", fmt_expr(&self.last_expr))
        } else {
            String::new()
        }
    }
}

impl Default for CalcState {
    fn default() -> Self {
        Self::new()
    }
}

/// 3+ digit repdigit integers only (777, 1111, ...). Decimals never count:
/// the mockup excludes them because the point would make digits non-uniform.
pub fn is_repdigit(s: &str) -> bool {
    let t = s.strip_prefix('-').unwrap_or(s);
    if t.len() < 3 || t.contains('.') {
        return false;
    }
    let first = t.as_bytes()[0];
    t.bytes().all(|b| b == first) && first.is_ascii_digit()
}

/// Port of the mockup's `sqrtStr`: exact decimal square root rounded to
/// 12 fractional digits (a √ result is a confirmed value, so no f64).
fn sqrt_str(s: &str) -> Option<String> {
    if s.is_empty() || s == "-" {
        return None;
    }
    Dec::parse(s).sqrt().map(|d| d.to_string_dec())
}

/// Thousands separators for one plain decimal string (display only; the
/// stored value is never touched). Non-numeric text passes through.
pub fn fmt_num_str(s: &str) -> String {
    let (neg, body) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (ip, fp) = match body.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (body, None),
    };
    if ip.is_empty() || !ip.bytes().all(|b| b.is_ascii_digit()) {
        return s.to_string();
    }
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    let n = ip.len();
    for (i, c) in ip.chars().enumerate() {
        if i > 0 && (n - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(fp) = fp {
        out.push('.');
        out.push_str(fp);
    }
    out
}

/// Display form of an internal expression: × ÷ − glyphs and thousands
/// separators per number (the mockup's `dispExpr` + `fmtNumStr`).
pub fn fmt_expr(expr: &str) -> String {
    let mut out = String::new();
    let mut num = String::new();
    let flush = |num: &mut String, out: &mut String| {
        if !num.is_empty() {
            out.push_str(&fmt_num_str(num));
            num.clear();
        }
    };
    for c in expr.chars() {
        match c {
            '0'..='9' | '.' => num.push(c),
            '-' => {
                // A '-' at the start or right after an operator belongs to
                // the number (negative literal); otherwise it is the minus
                // operator. Either way it displays as −, so just keep it
                // attached where the tokenizer would.
                if num.is_empty() && (out.is_empty() || out.ends_with(['×', '÷', '+', '−', '^'])) {
                    num.push('-');
                } else {
                    flush(&mut num, &mut out);
                    out.push('−');
                }
            }
            '*' => {
                flush(&mut num, &mut out);
                out.push('×');
            }
            '/' => {
                flush(&mut num, &mut out);
                out.push('÷');
            }
            '+' | '^' => {
                flush(&mut num, &mut out);
                out.push(c);
            }
            _ => {
                flush(&mut num, &mut out);
                out.push(c);
            }
        }
    }
    flush(&mut num, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calc_after(keys: &str) -> CalcState {
        let mut c = CalcState::new();
        for k in keys.chars() {
            match k {
                '0'..='9' | '.' => {
                    c.press_digit(k);
                }
                '+' | '-' | '*' | '/' | '^' => {
                    c.press_operator(k);
                }
                '=' => {
                    c.press_equals();
                }
                'C' => {
                    c.press_clear();
                }
                'B' => {
                    c.press_backspace();
                }
                '%' => {
                    c.press_percent();
                }
                'R' => {
                    c.press_sqrt();
                }
                _ => {}
            }
        }
        c
    }

    #[test]
    fn basic_entry_and_equals() {
        let c = calc_after("12+3=");
        assert_eq!(c.result, "15");
        assert_eq!(c.value_line(), "15");
        assert_eq!(c.expr_line(), "12+3 =");
        // Exact decimal: no float error.
        let c = calc_after("0.1+0.2=");
        assert_eq!(c.result, "0.3");
        // Precedence and right-associative power.
        let c = calc_after("2+3*4=");
        assert_eq!(c.result, "14");
        let c = calc_after("2^3^2=");
        assert_eq!(c.result, "512");
    }

    #[test]
    fn constant_calc_and_pitch() {
        let mut c = calc_after("5+3=");
        assert_eq!(c.result, "8");
        assert_eq!(c.pitch_stage, 1);
        c.press_equals();
        assert_eq!(c.result, "11");
        c.press_equals();
        assert_eq!(c.result, "14");
        // A digit starts a new calculation and drops the constant.
        c.press_digit('7');
        assert_eq!(c.expr, "7");
        assert!(!c.just_eval);
        // C resets the pitch stage.
        c.press_clear();
        assert_eq!(c.pitch_stage, 0);
    }

    #[test]
    fn operator_continues_from_result() {
        let mut c = calc_after("5+3=");
        c.press_operator('*');
        assert_eq!(c.expr, "8*");
        c.press_digit('2');
        c.press_equals();
        assert_eq!(c.result, "16");
    }

    #[test]
    fn errors_and_recovery() {
        let mut c = calc_after("1/0=");
        assert!(c.error);
        assert_eq!(c.value_line(), "Error");
        c.press_digit('5');
        assert!(!c.error);
        assert_eq!(c.expr, "5");
        // √ of a negative segment errors.
        let mut c = calc_after("-9");
        assert_eq!(c.press_sqrt(), CalcEvent::Error);
        assert!(c.error);
    }

    #[test]
    fn sqrt_and_percent_on_segments() {
        let mut c = calc_after("9");
        c.press_sqrt();
        assert_eq!(c.expr, "3");
        let mut c = calc_after("2+9");
        c.press_sqrt();
        assert_eq!(c.expr, "2+3");
        let mut c = calc_after("50");
        c.press_percent();
        assert_eq!(c.expr, "0.5");
        let mut c = calc_after("200+10");
        c.press_percent();
        assert_eq!(c.expr, "200+0.1");
        // √ on a confirmed result.
        let mut c = calc_after("16=");
        c.press_sqrt();
        assert_eq!(c.result, "4");
        // Exact √ even where f64 loses the low digits.
        let mut c = calc_after("999999999998");
        c.press_sqrt();
        assert_eq!(c.expr, "999999.999999");
    }

    #[test]
    fn sqrt_and_percent_on_result_count_as_results() {
        let mut c = calc_after("16=");
        assert_eq!((c.pitch_stage, c.completed_count), (1, 1));
        c.press_sqrt();
        assert_eq!((c.pitch_stage, c.completed_count), (2, 2));
        c.press_percent();
        assert_eq!(c.result, "0.04");
        assert_eq!((c.pitch_stage, c.completed_count), (3, 3));
        // Pressing = again on a plain value (no constant) is not a new result.
        c.press_equals();
        assert_eq!(c.pitch_stage, 3);
        // Negative repdigits count (decided 2026-12-09).
        assert!(is_repdigit("-111"));
    }

    #[test]
    fn input_guards() {
        // Duplicate dot ignored; leading zero replaced; 12-digit cap.
        let c = calc_after("1.2.3");
        assert_eq!(c.expr, "1.23");
        let c = calc_after("05");
        assert_eq!(c.expr, "5");
        let c = calc_after("1234567890123");
        assert_eq!(c.expr, "123456789012");
        // Operator replacement.
        let c = calc_after("5+*3=");
        assert_eq!(c.result, "15");
        // Backspace after equals clears the expression.
        let mut c = calc_after("5+3=");
        c.press_backspace();
        assert_eq!(c.expr, "");
        assert!(!c.just_eval);
    }

    #[test]
    fn repeating_and_history() {
        let c = calc_after("1/3=");
        assert_eq!(c.result, "0.333333333333");
        assert_eq!(c.value_line(), "0.333333333333…");
        assert_eq!(c.history.len(), 1);
        assert!(c.history[0].repeating);
    }

    #[test]
    fn formatting() {
        assert_eq!(fmt_num_str("1234567.89"), "1,234,567.89");
        assert_eq!(fmt_num_str("-1234"), "-1,234");
        assert_eq!(fmt_num_str("0.333333333333"), "0.333333333333");
        assert_eq!(fmt_expr("1234+5*6"), "1,234+5×6");
        assert_eq!(fmt_expr("10/4"), "10÷4");
        assert_eq!(fmt_expr("-5+3"), "-5+3");
        assert_eq!(fmt_expr("5*-3"), "5×-3");
        assert!(is_repdigit("777"));
        assert!(is_repdigit("-1111"));
        assert!(!is_repdigit("0.777"));
        assert!(!is_repdigit("77"));
    }
}
