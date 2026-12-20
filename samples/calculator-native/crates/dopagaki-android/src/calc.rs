//! Calculator input state: a faithful port of the mockup's key handling
//! (`pressDigit` / `pressOperator` / `pressEquals` / `pressUtil` /
//! `pressSqrt` / `pressPercent`), with all arithmetic delegated to
//! `dopagaki_core`'s exact decimal layer. A confirmed value therefore
//! never differs from the mockup; only the presentation differs.
//!
//! The internal expression uses ASCII operators (`+ - * / ^`); display
//! formatting (× ÷ glyphs, thousands separators) happens here too, so the
//! renderer only ever sees final strings.

use dopagaki_core::bigint::BigInt;
use dopagaki_core::eval::{tokenize, Token};
use dopagaki_core::{evaluate, last_op_operand, Dec};

/// A ×/÷ repeat plan: the confirmed operation drawn as repeated
/// addition/subtraction hits. Process values come from exact decimal
/// arithmetic; the final confirmed value still comes from `evaluate`.
#[derive(Clone, Debug, PartialEq)]
pub struct RepeatPlan {
    pub op: char,
    pub n: u32,
    pub base: Dec,
    pub delta: Dec,
    pub visual: u32,
    pub chunk: u32,
    pub duration_ms: u32,
}

impl RepeatPlan {
    pub fn value_at(&self, hits: u32) -> String {
        if self.op == '*' {
            self.base.mul(&Dec::parse(&hits.to_string())).to_string_dec()
        } else {
            self.base
                .add(&self.delta.mul(&Dec::parse(&hits.to_string())), false)
                .to_string_dec()
        }
    }

    pub fn delta_text(&self, hits: u32) -> String {
        let d = self.delta.mul(&Dec::parse(&hits.to_string()));
        if d.is_zero() {
            return "+0".to_string();
        }
        let raw = d.to_string_dec();
        let text = if let Some(rest) = raw.strip_prefix('-') {
            format!("−{}", fmt_num_str(rest))
        } else {
            format!("+{}", fmt_num_str(&raw))
        };
        text.chars().take(11).collect()
    }
}

/// A collapsed intermediate result (chain calculation).
#[derive(Clone, Debug, PartialEq)]
pub struct MidInfo {
    pub before: String,
    pub value: String,
    pub steps: u32,
    pub repeat: Option<RepeatPlan>,
}

/// What a key press produced, so the app layer can hook effects without
/// re-deriving mockup state (heat, collapse, repeat and payout inputs).
#[derive(Clone, Debug, PartialEq)]
pub enum CalcEvent {
    NoChange,
    Changed,
    Digit { level: u32, accepted: bool },
    Operator { level: u32, mid: Option<MidInfo> },
    Result {
        value: String,
        expr: String,
        repeating: bool,
        repdigit: bool,
        heat: u32,
        repeat: Option<RepeatPlan>,
        simple_addition: bool,
    },
    SqrtResult { value: String, repdigit: bool },
    SqrtSegment { level: u32 },
    Percent { level: u32 },
    Clear,
    Backspace,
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
    /// Progress score for the current calculation. It only rises within a
    /// calculation and resets when a new calculation starts or on C.
    pub heat: u32,
    pub collapse_count: u32,
    pub pending_repeating: bool,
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
            heat: 0,
            collapse_count: 0,
            pending_repeating: false,
        }
    }

    /// A signature of everything that counts as "the value" for the
    /// breakout combo rule (the mockup's `gameValueSig`).
    pub fn value_sig(&self) -> String {
        format!("{}|{}|{}|{}", self.expr, self.result, self.just_eval, self.error)
    }

    pub fn reset_heat(&mut self) {
        self.heat = 0;
        self.collapse_count = 0;
        self.pending_repeating = false;
    }

    pub fn compute_progress(&self, expr: &str) -> u32 {
        if expr.is_empty() {
            return 0;
        }
        let clean = expr.trim_end_matches(|c| OP_CHARS.contains(&c));
        if clean.is_empty() || clean == "-" {
            return 1;
        }
        let toks = tokenize(clean);
        let mut terms = 0u32;
        let mut digits = 0u32;
        for tok in &toks {
            if let Token::Num(v) = tok {
                if !v.is_empty() && v != "-" {
                    terms += 1;
                    digits += v.chars().filter(|c| *c != '-' && *c != '.').count() as u32;
                }
            }
        }
        if terms == 0 {
            return 1;
        }
        1 + terms.saturating_sub(1) * 2
            + digits.saturating_sub(terms) / 2
            + self.collapse_count * 2
    }

    pub fn sync_heat(&mut self) -> u32 {
        let score = self.compute_progress(&self.expr.clone());
        if score > self.heat {
            self.heat = score;
        }
        self.heat
    }

    fn try_collapse(&mut self, incoming_op: char) -> Result<Option<(String, String, u32)>, ()> {
        fn prec(op: char) -> u8 {
            match op {
                '^' => 3,
                '*' | '/' => 2,
                _ => 1,
            }
        }
        let mut toks = tokenize(&self.expr);
        if toks.len() < 3 {
            return Ok(None);
        }
        let incoming_prec = prec(incoming_op);
        let mut steps = 0u32;
        let mut last_value = String::new();
        while toks.len() >= 3 {
            let n = toks.len();
            let op = match toks[n - 2] {
                Token::Op(op) => op,
                _ => break,
            };
            // ^ is right-associative: 2^3^2 must stay 2^(3^2)=512, so an
            // equal-precedence ^ is not settled yet.
            if prec(op) < incoming_prec || (op == '^' && incoming_op == '^') {
                break;
            }
            let left = match &toks[n - 3] {
                Token::Num(v) => v.clone(),
                _ => break,
            };
            let right = match &toks[n - 1] {
                Token::Num(v) => v.clone(),
                _ => break,
            };
            let out = evaluate(&format!("{left}{op}{right}")).map_err(|_| ())?;
            if out.repeating {
                self.pending_repeating = true;
            }
            last_value = out.value.clone();
            toks.splice(n - 3..n, [Token::Num(out.value)]);
            steps += 1;
        }
        if steps == 0 {
            return Ok(None);
        }
        let collapsed = toks
            .iter()
            .map(|t| match t {
                Token::Num(v) => v.clone(),
                Token::Op(op) => op.to_string(),
            })
            .collect::<String>();
        Ok(Some((collapsed, last_value, steps)))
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
            self.reset_heat();
            let level = self.sync_heat();
            return CalcEvent::Digit { level, accepted: true };
        }
        if d == '.' {
            let seg = self.segment();
            if seg.contains('.') {
                return CalcEvent::Digit { level: self.heat.max(1), accepted: false };
            }
            if seg.is_empty() || seg == "-" {
                self.expr.push_str("0.");
            } else {
                self.expr.push('.');
            }
            let level = self.sync_heat();
            return CalcEvent::Digit { level, accepted: true };
        }
        let seg = self.segment();
        let digits = seg.chars().filter(|&c| c != '-' && c != '.').count();
        if digits >= 12 {
            return CalcEvent::Digit { level: self.heat.max(1), accepted: false };
        }
        if seg == "0" {
            self.expr.pop();
            self.expr.push(d);
        } else {
            self.expr.push(d);
        }
        let level = self.sync_heat();
        CalcEvent::Digit { level, accepted: true }
    }

    pub fn press_operator(&mut self, op: char) -> CalcEvent {
        if self.error {
            return CalcEvent::NoChange;
        }
        if self.just_eval {
            self.reset_heat();
            self.expr = format!("{}{}", self.result, op);
            self.just_eval = false;
            let level = self.sync_heat();
            return CalcEvent::Operator { level, mid: None };
        }
        if self.expr.is_empty() {
            if op == '-' {
                self.expr.push('-');
                let level = self.sync_heat();
                return CalcEvent::Operator { level, mid: None };
            }
            return CalcEvent::NoChange;
        }
        if self.expr == "-" {
            return CalcEvent::NoChange;
        }
        if OP_CHARS.contains(&self.expr.chars().last().unwrap()) {
            self.expr.pop();
            self.expr.push(op);
            let level = self.sync_heat();
            return CalcEvent::Operator { level, mid: None };
        }

        let before = self.expr.clone();
        match self.try_collapse(op) {
            Err(()) => {
                self.last_expr = before;
                self.error = true;
                self.just_eval = false;
                self.reset_heat();
                CalcEvent::Error
            }
            Ok(Some((collapsed, value, steps))) => {
                self.collapse_count += steps;
                let repeat = mul_div_repeat_plan(&before);
                self.expr = format!("{collapsed}{op}");
                let level = self.sync_heat();
                CalcEvent::Operator {
                    level,
                    mid: Some(MidInfo { before, value, steps, repeat }),
                }
            }
            Ok(None) => {
                self.expr.push(op);
                let level = self.sync_heat();
                CalcEvent::Operator { level, mid: None }
            }
        }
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
                self.reset_heat();
                CalcEvent::Error
            }
            Ok(out) => {
                let was_just_eval = self.just_eval && !is_const_repeat;
                self.last_expr = e.clone();
                self.result = out.value.clone();
                self.just_eval = true;
                let special = out.repeating || self.pending_repeating;
                self.last_repeating = special;
                self.const_op = last_op_operand(&e);
                self.push_history(e.clone(), out.value.clone(), special);
                if !was_just_eval {
                    self.count_result();
                }
                let repdigit = is_repdigit(&out.value);
                let rd = digit_count(&out.value);
                let base_score = self.heat.max(self.compute_progress(&e));
                let digit_bonus = if rd >= 11 {
                    5
                } else if rd == 10 {
                    3
                } else if rd == 9 {
                    2
                } else if rd == 8 {
                    1
                } else {
                    0
                };
                let mut saved_heat = base_score + digit_bonus + if self.completed_count >= 4 { 1 } else { 0 };
                saved_heat = saved_heat.max(5);
                if rd >= 11 || self.completed_count >= 4 {
                    saved_heat = saved_heat.max(8);
                } else if rd == 10 {
                    saved_heat = saved_heat.max(7);
                } else if rd == 9 {
                    saved_heat = saved_heat.max(6);
                }
                if !special && base_score < 9 && saved_heat > 8 {
                    saved_heat = 8;
                }
                if special || repdigit {
                    saved_heat = saved_heat.max(10);
                }
                self.heat = saved_heat;
                CalcEvent::Result {
                    repdigit,
                    value: out.value,
                    expr: e.clone(),
                    repeating: special,
                    heat: saved_heat,
                    repeat: mul_div_repeat_plan(&e),
                    simple_addition: is_simple_addition(&e),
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
        self.reset_heat();
        CalcEvent::Clear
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
        CalcEvent::Backspace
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
                    self.reset_heat();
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
                    let repdigit = is_repdigit(&r);
                    CalcEvent::SqrtResult { value: r, repdigit }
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
                    self.reset_heat();
                    CalcEvent::Error
                }
                Some(r) => {
                    self.expr.truncate(st);
                    self.expr.push_str(&r);
                    let level = self.sync_heat();
                    CalcEvent::SqrtSegment { level }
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
                return CalcEvent::Percent { level: self.heat.max(1) };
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
                let level = self.sync_heat();
                CalcEvent::Percent { level }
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
        self.reset_heat();
        self.sync_heat();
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

pub fn digit_count(s: &str) -> u32 {
    s.chars().filter(|c| *c != '-' && *c != '.').count() as u32
}

/// Mockup grade tiers: blue 210, green 145, red 4, gold 45, rainbow -1.
pub fn tier_hue(heat: u32) -> f32 {
    if heat >= 9 {
        -1.0
    } else if heat >= 7 {
        45.0
    } else if heat >= 5 {
        4.0
    } else if heat >= 3 {
        145.0
    } else {
        210.0
    }
}

pub fn is_simple_addition(expr: &str) -> bool {
    let mut has_plus = false;
    for tok in tokenize(expr) {
        if let Token::Op(op) = tok {
            if op != '+' {
                return false;
            }
            has_plus = true;
        }
    }
    has_plus
}

/// Build the ×/÷ repeat plan for the last × or ÷ in an expression,
/// following the same left-to-right ×÷ folding as `evaluate`.
pub fn mul_div_repeat_plan(expr: &str) -> Option<RepeatPlan> {
    let toks = tokenize(expr);
    let mut vals: Vec<Dec> = Vec::new();
    let mut ops: Vec<char> = Vec::new();
    for tok in toks {
        match tok {
            Token::Num(v) => vals.push(Dec::parse(&v)),
            Token::Op(op) => ops.push(op),
        }
    }
    if vals.is_empty() || ops.contains(&'^') {
        return None;
    }
    let mut stack: Vec<Dec> = vec![vals[0].clone()];
    let mut found: Option<(char, Dec, Dec)> = None;
    for k in 0..ops.len() {
        let right = vals.get(k + 1)?.clone();
        if ops[k] == '*' || ops[k] == '/' {
            let left = stack.pop()?;
            found = Some((ops[k], left.clone(), right.clone()));
            let r = if ops[k] == '/' {
                left.div(&right)?
            } else {
                left.mul(&right)
            };
            stack.push(r);
        } else {
            stack.push(right);
        }
    }
    let (op, left, right) = found?;
    let (n, base, delta) = if op == '*' {
        let n = right.to_string_dec().parse::<f64>().ok()?.abs().round();
        if n < 2.0 || left.is_zero() || n > u32::MAX as f64 {
            return None;
        }
        (n as u32, left.clone(), left)
    } else {
        if right.is_zero() || left.is_zero() {
            return None;
        }
        let lm = left.m.abs().mul_pow10(right.s.max(0) as usize);
        let rm = right.m.abs().mul_pow10(left.s.max(0) as usize);
        let q = lm.divmod(&rm).0;
        if q.cmp(&BigInt::from_i64(2)) == std::cmp::Ordering::Less {
            return None;
        }
        let cnt = q.to_i64().unwrap_or(100_000).min(100_000) as u32;
        let delta_m = if left.m.is_negative() {
            right.m.abs()
        } else {
            right.m.abs().negated()
        };
        (cnt, left, Dec { m: delta_m, s: right.s })
    };
    let visual0 = n.min(40);
    let chunk = n.div_ceil(visual0);
    let visual = n.div_ceil(chunk);
    let dur = if n <= 10 {
        300.0
    } else if n <= 1000 {
        300.0 + 700.0 * ((n as f64).log10() - 1.0) / 2.0
    } else {
        1100.0
    };
    Some(RepeatPlan {
        op,
        n,
        base,
        delta,
        visual,
        chunk,
        duration_ms: (dur * 0.45).round() as u32,
    })
}

/// Continuous count-up value: final value × eased progress, computed in
/// exact decimal with the mockup's 1/10000 progress quantisation.
pub fn count_up_eased(value: &str, e: f32) -> String {
    let d = Dec::parse(value);
    let scaled = d.m.mul_small((e.clamp(0.0, 1.0) * 10_000.0).round() as u32);
    let q = scaled.divmod(&BigInt::from_i64(10_000)).0;
    Dec { m: q, s: d.s }.norm().to_string_dec()
}

pub fn count_up_text(value: &str, step: u32, waves: u32) -> String {
    let d = Dec::parse(value);
    let q = d
        .m
        .mul_small(step)
        .divmod(&BigInt::from_i64(waves.max(1) as i64))
        .0;
    Dec { m: q, s: d.s }.norm().to_string_dec()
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
    #[test]
    fn chain_collapse_only_when_precedence_is_settled() {
        let mut c = CalcState::new();
        for k in "2+3".chars() {
            if k.is_ascii_digit() { c.press_digit(k); } else { c.press_operator(k); }
        }
        match c.press_operator('+') {
            CalcEvent::Operator { mid: Some(mid), .. } => {
                assert_eq!(mid.before, "2+3");
                assert_eq!(mid.value, "5");
            }
            other => panic!("expected mid collapse, got {other:?}"),
        }
        assert_eq!(c.expr, "5+");
        c.press_digit('4');
        c.press_equals();
        assert_eq!(c.result, "9");

        // 2+3× must not collapse 2+3; × binds tighter.
        let mut c = calc_after("2+3");
        match c.press_operator('*') {
            CalcEvent::Operator { mid: None, .. } => {}
            other => panic!("expected no collapse, got {other:?}"),
        }
        assert_eq!(c.expr, "2+3*");
        c.press_digit('4');
        c.press_equals();
        assert_eq!(c.result, "14");

        let mut c = calc_after("2*3");
        match c.press_operator('*') {
            CalcEvent::Operator { mid: Some(mid), .. } => assert_eq!(mid.value, "6"),
            other => panic!("expected mid collapse, got {other:?}"),
        }
        c.press_digit('4');
        c.press_equals();
        assert_eq!(c.result, "24");

        let mut c = calc_after("10-4");
        match c.press_operator('-') {
            CalcEvent::Operator { mid: Some(mid), .. } => assert_eq!(mid.value, "6"),
            other => panic!("expected mid collapse, got {other:?}"),
        }
        c.press_digit('3');
        c.press_equals();
        assert_eq!(c.result, "3");
    }

    #[test]
    fn repeat_plans_never_reveal_answer_early() {
        let p = mul_div_repeat_plan("5*5").unwrap();
        assert_eq!(p.value_at(0), "0");
        assert_eq!(p.value_at(1), "5");
        assert_eq!(p.value_at(5), "25");
        assert_eq!(p.duration_ms, 135);
        let p = mul_div_repeat_plan("100/10").unwrap();
        assert_eq!(p.value_at(0), "100");
        assert_eq!(p.value_at(1), "90");
        assert_eq!(p.value_at(10), "0");
        // Non-terminating division: integer hits count down, exact result
        // is still the evaluate() value, not the repeat residue.
        let p = mul_div_repeat_plan("10/3").unwrap();
        assert_eq!(p.n, 3);
        assert_eq!(p.value_at(3), "1");
        assert_eq!(evaluate("10/3").unwrap().value, "3.333333333333");
        assert!(mul_div_repeat_plan("2^3*4").is_none());
    }

    #[test]
    fn heat_is_progress_based_and_count_up_is_exact() {
        let mut c = calc_after("123+456");
        assert!(c.heat >= 3);
        let heat = c.heat;
        c.press_backspace();
        assert_eq!(c.heat, heat, "shortening the expression does not lower heat");
        assert_eq!(count_up_eased("100", 0.5), "50");
        assert_eq!(count_up_eased("-100", 0.25), "-25");
        assert_eq!(count_up_text("10", 1, 4), "2");
        assert_eq!(count_up_text("10.0", 1, 4), "2.5");
        assert!(is_simple_addition("1+2+3"));
        assert!(!is_simple_addition("1+2*3"));
    }

}
