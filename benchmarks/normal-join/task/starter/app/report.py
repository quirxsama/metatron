"""Integration layer: render a three-line order report.

This file is fixed. It shows the public interface both edited modules must
satisfy; do not change it.
"""

from app import formatting, pricing


def render_report(items: list[dict]) -> str:
    """Render the report lines without a trailing newline."""
    totals = pricing.order_total(items)
    percent = pricing.discount_percent(totals["subtotal_cents"])
    return "\n".join(
        [
            f"Subtotal: {formatting.format_money(totals['subtotal_cents'])}",
            f"Discount ({percent}%): {formatting.format_money(totals['discount_cents'])}",
            f"Total: {formatting.format_money(totals['total_cents'])}",
        ]
    )
