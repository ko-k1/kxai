use crate::order::Order;

pub fn line(order: &Order) -> String {
    format!(
        "{} {} {} x {:.2} = {:.2}",
        order.id,
        order.sku,
        order.quantity,
        order.unit_price,
        order.total()
    )
}

pub fn summary(orders: &[&Order]) -> String {
    let total = orders.iter().fold(0.0, |sum, order| sum + order.total());
    let noun = if orders.len() == 1 { "order" } else { "orders" };
    format!("{} {noun}, total {total:.2}", orders.len())
}
