use stock::{total, Item};

fn main() {
    let items = vec![
        Item::new("bolt", 40),
        Item::new("washer", 25),
        Item::new("nut"),
    ];
    for item in &items {
        println!("{:<8} {:>4}", item.name, item.qty);
    }
    println!("{:<8} {:>4}", "total", total(&items));
}
