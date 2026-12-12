# Formatting task

Implement `app/formatting.py` in the workspace. This is the only file you may
change in this task.

## `format_money(cents)`

Return a US dollar string for an integer number of cents:

- Always exactly two decimal places.
- A `$` immediately before the first dollar digit.
- Group dollar digits in threes with commas.
- A negative amount places the minus sign before the `$` and formats the
  absolute value: `-123456` becomes `-$1,234.56`.
- No spaces, no currency code, no rounding (the input is already cents).

`format_money` must reject a non-integer or a boolean with `ValueError`.
Negative integers are valid.

Do not use floating point. Do not import third-party packages.

## Examples

```python
format_money(0) == "$0.00"
format_money(5) == "$0.05"
format_money(100) == "$1.00"
format_money(123456) == "$1,234.56"
format_money(123456789) == "$1,234,567.89"
format_money(-123456) == "-$1,234.56"
```

## Non-goals

Do not change `app/pricing.py`, the fixed integration files, or anything
outside your assigned file. Do not add tests, dependencies or new files.
