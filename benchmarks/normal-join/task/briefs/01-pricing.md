# Pricing task

Implement `app/pricing.py` in the workspace. This is the only file you may
change in this task.

## `discount_percent(subtotal_cents)`

Return the discount percentage for a subtotal in cents:

| Subtotal in cents | Percent |
|---:|---:|
| below 10,000 | 0 |
| 10,000 through 49,999 | 5 |
| 50,000 and above | 10 |

`discount_percent` must reject a non-integer subtotal, a boolean, or a negative
subtotal with `ValueError`.

## `order_total(items)`

`items` is a JSON-derived list. Each item is a dict with **exactly** the keys
`unit_cents` and `quantity`, both non-negative integers and neither a boolean.
Compute:

- `subtotal_cents = sum(unit_cents * quantity)`
- `percent = discount_percent(subtotal_cents)`
- `discount_cents = (subtotal_cents * percent + 50) // 100` (half-up to the
  nearest cent, using integer arithmetic only)
- `total_cents = subtotal_cents - discount_cents`

Return a new dict with exactly the keys `subtotal_cents`, `discount_cents` and
`total_cents`, all integers.

An empty list is valid and returns zero for all three values. For any other
invalid input, raise `ValueError`: `items` not a list, an item not a dict, an
item with missing or extra keys, or a value that is not a non-negative integer
(booleans are invalid).

Do not use floating point. Do not import third-party packages.

## Examples

```python
discount_percent(9_999) == 0
discount_percent(10_000) == 5
discount_percent(50_000) == 10

order_total([]) == {"subtotal_cents": 0, "discount_cents": 0, "total_cents": 0}
order_total([{"unit_cents": 10010, "quantity": 1}]) == {
    "subtotal_cents": 10010,
    "discount_cents": 501,
    "total_cents": 9509,
}
```

## Non-goals

Do not change `app/formatting.py`, the fixed integration files, or anything
outside your assigned file. Do not add tests, dependencies or new files.
