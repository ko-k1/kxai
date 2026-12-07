use ledger::entry::{calc, parse};

#[test]
fn the_balance_adds_every_entry() {
    let entries = parse("+10.00 a\n-2.50 b\n\n# skipped\n+0.05 c\n").unwrap();
    assert_eq!(calc(&entries), 755);
}
