import os
import time

import pytest


def test_math_add():
    assert 1 + 1 == 2


def test_math_mul():
    assert 6 * 7 == 42


def test_string_strip():
    assert "  testx-ng  ".strip() == "testx-ng"


def test_list_sort():
    assert sorted([3, 1, 2]) == [1, 2, 3]


def test_configurable_failure():
    if os.environ.get("DEMO_FAIL", "0") == "1":
        assert False, "intentional demo failure for retry verification"
    assert True


@pytest.mark.skip(reason="演示跳过状态上报")
def test_skipped_demo():
    assert True


def test_optional_slow():
    sleep_secs = float(os.environ.get("DEMO_SLEEP_SECS", "0") or "0")
    if sleep_secs > 0:
        time.sleep(sleep_secs)
    assert True
