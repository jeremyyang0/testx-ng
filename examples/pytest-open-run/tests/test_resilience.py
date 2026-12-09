import os
import time

import pytest


def test_before_crash():
    assert True


def test_hard_crash():
    """当 DEMO_CRASH=1 时模拟 C 扩展段错误或 pytest-timeout os._exit() 硬崩溃。"""
    if os.environ.get("DEMO_CRASH", "0") == "1":
        os._exit(139)
    assert True


def test_after_crash_1():
    assert 2 + 2 == 4


def test_after_crash_2():
    assert "resilient".upper() == "RESILIENT"


def test_hang_for_watchdog():
    """当 DEMO_HANG_SECS > 0 时模拟 C 扩展/GUI 永久挂死，由平台服务端看门狗触发强杀。"""
    hang = float(os.environ.get("DEMO_HANG_SECS", "0") or "0")
    if hang > 0:
        time.sleep(hang)
    assert True


def test_after_hang():
    assert len([1, 2, 3]) == 3
