use orders::filter::Filter;
use orders::order::{parse_lines, Order};
use orders::report;

const INPUT: &str = r#"{"id":"A1","sku":"widget-red","quantity":2,"unit_price":12.5}
{"id":"A2","sku":"gadget","quantity":1,"unit_price":80.0}

{"id":"A3","sku":"widget-blue","quantity":4,"unit_price":3.0}
"#;

fn orders() -> Vec<Order> {
    parse_lines(INPUT).unwrap()
}

#[test]
fn every_order_is_read_and_blank_lines_skipped() {
    let orders = orders();
    assert_eq!(orders.len(), 3);
    assert_eq!(orders[2].total(), 12.0);
}

#[test]
fn a_bad_line_names_its_number() {
    let error = parse_lines("{\"id\":\"A1\"}\n").unwrap_err();
    assert!(error.starts_with("line 1:"), "{error}");
}

#[test]
fn the_sku_pattern_keeps_matching_orders() {
    let orders = orders();
    let kept = Filter::new().sku("^widget-").unwrap().apply(&orders);
    let ids: Vec<&str> = kept.iter().map(|order| order.id.as_str()).collect();
    assert_eq!(ids, ["A1", "A3"]);
}

#[test]
fn the_summary_counts_and_sums() {
    let orders = orders();
    let kept = Filter::new().apply(&orders);
    assert_eq!(report::summary(&kept), "3 orders, total 117.00");
    assert_eq!(report::line(kept[0]), "A1 widget-red 2 x 12.50 = 25.00");
}
