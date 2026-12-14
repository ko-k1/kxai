# orders

Lists orders and their total.

```
orders [--min-total AMOUNT] [--sku PATTERN] < orders.jsonl
```

- `--min-total AMOUNT` keeps the orders whose total is at least `AMOUNT`.
- `--sku PATTERN` keeps the orders whose SKU matches the regular expression `PATTERN`.

Each kept order prints as `<id> <sku> <quantity> x <unit price> = <total>`,
then a last line gives the count and the sum, such as `2 orders, total 75.00`.

An empty input lists nothing and prints `0 orders, total 0.00`.
