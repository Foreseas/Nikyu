"""Optional real-tool demo: intentionally produces 100 passes and one failure.

Run explicitly with `nikyu run -- python -m pytest examples/pytest_demo.py -v`.
Requires pytest; it is not a dependency of Nikyu itself.
"""
import pytest


@pytest.mark.parametrize("customer", range(100))
def test_valid_customer(customer):
    assert customer >= 0


def test_failed_payment():
    expected_customer = 9007199254740993
    actual_customer = 9007199254740994
    assert actual_customer == expected_customer
