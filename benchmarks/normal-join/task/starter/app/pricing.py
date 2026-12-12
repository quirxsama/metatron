"""Pricing rules for the order report.

See task/briefs/01-pricing.md for the full contract.
"""


def discount_percent(subtotal_cents: int) -> int:
    """Return the discount percentage for a subtotal in cents."""
    raise NotImplementedError("discount_percent is not implemented")


def order_total(items: list[dict]) -> dict:
    """Return subtotal, discount and total in cents for the given items."""
    raise NotImplementedError("order_total is not implemented")
