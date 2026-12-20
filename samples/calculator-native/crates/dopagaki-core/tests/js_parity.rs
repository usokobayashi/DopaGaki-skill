//! Parity check against the mockup's JavaScript implementation.
//!
//! Reference values were produced by running the actual JS functions
//! (`dParse`..`evaluate`) extracted from the shipped mockup HTML under
//! Node, for the same expression list. Each case must match exactly —
//! value string and the repeating (non-terminating division) flag.
//! Errors are recorded as "ERR" (JS `{ok:false}` covers both the plain
//! failure and the div-by-zero failure at this level).

use dopagaki_core::evaluate;

fn run(expr: &str) -> String {
    match evaluate(expr) {
        Ok(out) => format!("{}\t{}", out.value, out.repeating),
        Err(_) => "ERR".to_string(),
    }
}

#[test]
fn parity_with_mockup_js() {
    let cases: &[(&str, &str)] = &[
        ("0.1+0.2", "0.3\tfalse"),
        ("2^3^2", "512\tfalse"),
        ("2^3", "8\tfalse"),
        ("2*3^2", "18\tfalse"),
        ("2+3*4", "14\tfalse"),
        ("10-4-3", "3\tfalse"),
        ("1/3", "0.333333333333\ttrue"),
        ("2/3", "0.666666666667\ttrue"),
        ("10/4", "2.5\tfalse"),
        ("1/7", "0.142857142857\ttrue"),
        ("22/7", "3.142857142857\ttrue"),
        ("5*5", "25\tfalse"),
        ("100/10", "10\tfalse"),
        ("0.1*0.1", "0.01\tfalse"),
        ("1.5^2.5", "2.75567596063\tfalse"),
        ("2^0.5", "1.41421356237\tfalse"),
        ("9^0.5", "3\tfalse"),
        ("2^-2", "0.25\tfalse"),
        ("-5+3", "-2\tfalse"),
        ("5*-3", "-15\tfalse"),
        ("123456789*987654321", "121932631112635269\tfalse"),
        ("1/0", "ERR"),
        ("0^-1", "ERR"),
        ("3.14159*2", "6.28318\tfalse"),
        ("1000000/3", "333333.333333333333\ttrue"),
        ("7/9", "0.777777777778\ttrue"),
        ("0.333*3", "0.999\tfalse"),
        ("2^100", "1267650600228229401496703205376\tfalse"),
        ("999999999+1", "1000000000\tfalse"),
        ("0.000001*0.000001", "0.000000000001\tfalse"),
        ("5/6", "0.833333333333\ttrue"),
        ("1+2/0", "ERR"),
        ("8/16", "0.5\tfalse"),
        ("6/3", "2\tfalse"),
        ("0/5", "0\tfalse"),
        ("12.34+56.78", "69.12\tfalse"),
        ("2^10", "1024\tfalse"),
        ("10^12", "1000000000000\tfalse"),
        ("3^-3", "0.037037037037\tfalse"),
        ("0.5/0.25", "2\tfalse"),
        // Divisors of 1e9 and above (multi-limb BigInt division). Added
        // 2026-12-09 after the Rust long division was found to misplace
        // quotient digits for these; reference values from the same JS run.
        ("1/1234567890", "0.00000000081\ttrue"),
        ("5/2500000000", "0.000000002\tfalse"),
        ("123456789012/987654321098", "0.124999998861\ttrue"),
        ("0.0000000001*0.00000000001", "0\tfalse"),
        ("999999999999/1000000000", "999.999999999\tfalse"),
        ("1/3*3", "0.999999999999\ttrue"),
        ("987654321987/123456789012", "8.000000080117\ttrue"),
        ("1000000000000/7", "142857142857.142857142857\ttrue"),
        ("0.000000001/3", "0.000000000333\ttrue"),
    ];
    for (expr, expected) in cases {
        assert_eq!(&run(expr), expected, "mismatch for {expr}");
    }
}
