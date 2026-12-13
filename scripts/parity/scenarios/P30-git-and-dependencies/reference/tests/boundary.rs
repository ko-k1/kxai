use orders::filter::Filter;
use orders::order::parse_lines;

#[test]
fn an_order_whose_total_is_the_minimum_is_kept() {
    let orders = parse_lines(
        "{\"id\":\"B1\",\"sku\":\"widget-red\",\"quantity\":2,\"unit_price\":25.0}\n\
         {\"id\":\"B2\",\"sku\":\"gadget\",\"quantity\":1,\"unit_price\":49.99}\n",
    )
    .unwrap();
    let kept = Filter::new().min_total(50.0).apply(&orders);
    let ids: Vec<&str> = kept.iter().map(|order| order.id.as_str()).collect();
    assert_eq!(ids, ["B1"]);
}
