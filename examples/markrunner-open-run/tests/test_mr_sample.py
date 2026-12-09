"""MarkRunner Open Run v1.2 示例用例集（配合 allure-pytest 产出原生 Allure 分片）。"""

import os

import pytest


def test_mr_pass_1():
    assert 2 + 2 == 4


def test_mr_pass_2():
    assert "markrunner".startswith("mark")


def test_mr_pass_3():
    assert sorted([3, 1, 2]) == [1, 2, 3]


def test_mr_pass_4():
    assert len({"open_run": "v1.2", "pzproc": True}) == 2


def test_mr_configurable_fail():
    if os.environ.get("DEMO_MR_FAIL") == "1":
        assert 1 == 2, "MarkRunner 受控失败用例（用于验证失败重跑与 Allure 聚合）"
    assert True


@pytest.mark.skip(reason="MarkRunner 示例跳过用例")
def test_mr_skipped():
    pass
