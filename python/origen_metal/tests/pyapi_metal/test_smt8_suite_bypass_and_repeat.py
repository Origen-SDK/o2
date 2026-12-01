"""End-to-end tests for native SMT8 suite bypass and repeated-suite execution."""

import json
from pathlib import Path
import pytest
import origen_metal._origen_metal as om


@pytest.fixture(autouse=True)
def reset_program_generator(tmp_path):
    """Reset global program-generation state and load a temporary SMT8 test template."""
    template_dir = tmp_path / "templates" / "v93ksmt8" / "sample_lib"
    template_dir.mkdir(parents=True)
    (template_dir / "sample_test.json").write_text(
        json.dumps(
            {
                "class_name": "sample_lib.SampleTest",
                "parameter_list": {
                    "pinList": "String",
                    "voltage": "Float",
                },
            }
        ),
        encoding="utf-8",
    )
    (template_dir / "empty_test.json").write_text(
        json.dumps(
            {
                "class_name": "sample_lib.EmptyTest",
                "parameter_list": {},
            }
        ),
        encoding="utf-8",
    )

    om.prog_gen.reset()
    om.prog_gen.set_test_template_load_path([str(tmp_path / "templates")])
    om.prog_gen.set_smt8_options(False, False, True, False, False)
    yield
    om.prog_gen.set_smt8_options(False, False, True, False, False)
    om.prog_gen.reset()


def _render_smt8(tmp_path, build_fn, out_name="out", create_limits_file=False, o1_formatting=False):
    om.prog_gen.reset()
    om.prog_gen.set_smt8_options(create_limits_file, False, True, o1_formatting, False)
    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(8)
    refs = om.prog_gen.start_new_flow("main", None, None, None)
    try:
        build_fn(interface, v93k)
    finally:
        om.prog_gen.end_flow(refs)
    out_dir = tmp_path / out_name
    files = om.prog_gen.render_program_for("V93KSMT8", str(out_dir))
    return {Path(p).name: Path(p).read_text(encoding="utf-8") for p in files}


def _new_suite(v93k, name, template="sample_test", pin_list="VDD", **suite_kwargs):
    tm = v93k.new_test_method(template, "sample_lib")
    if template == "sample_test" and pin_list is not None:
        tm.pinList = pin_list
    ts = v93k.new_test_suite(name, **suite_kwargs)
    ts.test_method = tm
    return ts


@pytest.mark.parametrize("o1_formatting", [False, True])
def test_suite_bypass_true_false_unset_and_cleared(tmp_path, o1_formatting):
    def build_unset(interface, v93k):
        ts = _new_suite(v93k, "vdd_check")
        ts.pattern = "pat_vdd"
        ts.spec = "spec_vdd"
        interface.add_test(ts, id="t_vdd")

    def build_false_kwarg(interface, v93k):
        ts = _new_suite(v93k, "vdd_check", bypass=False)
        ts.pattern = "pat_vdd"
        ts.spec = "spec_vdd"
        interface.add_test(ts, id="t_vdd")

    def build_cleared(interface, v93k):
        ts = _new_suite(v93k, "vdd_check", bypass=True)
        ts.pattern = "pat_vdd"
        ts.spec = "spec_vdd"
        ts.bypass = None
        interface.add_test(ts, id="t_vdd")

    def build_bypassed(interface, v93k):
        ts_attr = _new_suite(v93k, "vdd_check")
        ts_attr.pattern = "pat_vdd"
        ts_attr.spec = "spec_vdd"
        ts_attr.bypass = True
        interface.add_test(ts_attr, id="t_vdd")

        ts_kwarg = _new_suite(v93k, "empty_check", template="empty_test", bypass=True)
        interface.add_test(ts_kwarg, id="t_empty")

    unset_flow = _render_smt8(tmp_path, build_unset, "unset", o1_formatting=o1_formatting)["MAIN.flow"]
    false_flow = _render_smt8(tmp_path, build_false_kwarg, "false", o1_formatting=o1_formatting)["MAIN.flow"]
    cleared_flow = _render_smt8(tmp_path, build_cleared, "cleared", o1_formatting=o1_formatting)["MAIN.flow"]
    bypassed_flow = _render_smt8(tmp_path, build_bypassed, "bypassed", o1_formatting=o1_formatting)["MAIN.flow"]

    assert false_flow == unset_flow
    assert cleared_flow == unset_flow
    assert "bypass" not in unset_flow

    assert (
        "        suite vdd_check calls sample_lib.SampleTest {\n"
        "            measurement.pattern = setupRef(patterns.pat_vdd);\n"
        "            measurement.specification = setupRef(specs.spec_vdd);\n"
        "            pinList = \"VDD\";\n"
        "            bypass = true;\n"
        "        }\n"
    ) in bypassed_flow
    assert (
        "        suite empty_check calls sample_lib.EmptyTest {\n"
        "            bypass = true;\n"
        "        }\n"
    ) in bypassed_flow


def test_default_duplicate_suites_remain_unchanged_without_repeat(tmp_path):
    def build_default(interface, v93k):
        ts1 = _new_suite(v93k, "probe")
        ts2 = _new_suite(v93k, "probe")
        interface.add_test(ts1, id="t1")
        interface.add_test(ts2, id="t2")

    def build_explicit_false(interface, v93k):
        ts1 = _new_suite(v93k, "probe")
        ts2 = _new_suite(v93k, "probe")
        interface.add_test(ts1, id="t1", repeat=False)
        interface.add_test(ts2, id="t2", repeat=None)

    default_main = _render_smt8(tmp_path, build_default, "default")["MAIN.flow"]
    explicit_false_main = _render_smt8(tmp_path, build_explicit_false, "explicit_false")["MAIN.flow"]

    assert explicit_false_main == default_main
    assert "suite probe calls sample_lib.SampleTest {" in default_main
    assert "suite probe_1 calls sample_lib.SampleTest {" in default_main
    assert "        probe.execute();\n        probe_1.execute();\n" in default_main


def test_repeated_suite_deduplication_same_object_new_object_and_name(tmp_path):
    def build(interface, v93k):
        ts1 = _new_suite(v93k, "probe")
        ts2 = _new_suite(v93k, "probe")
        ts3 = _new_suite(v93k, "probe")
        interface.add_test(ts1, id="t1")
        interface.add_test(ts1, id="t2", repeat=True)
        interface.add_test(ts2, id="t3", repeat=True)
        interface.add_test("probe", id="t4", repeat=True)
        # Non-repeat after repeats gets probe_1 with no skipped index, and repeating ts3 runs probe_1
        interface.add_test(ts3, id="t5")
        interface.add_test(ts3, id="t6", repeat=True)

    main = _render_smt8(tmp_path, build, "dedup")["MAIN.flow"]
    assert main.count("suite probe calls ") == 1
    assert main.count("suite probe_1 calls ") == 1
    assert "probe_2" not in main
    assert (
        "        probe.execute();\n"
        "        probe.execute();\n"
        "        probe.execute();\n"
        "        probe.execute();\n"
        "        probe_1.execute();\n"
        "        probe_1.execute();\n"
    ) in main


def test_repeated_suite_preserves_conditions_on_pass_on_fail_and_bins(tmp_path):
    def build(interface, v93k):
        ts1 = _new_suite(v93k, "continuity")
        ts2 = _new_suite(v93k, "continuity")
        interface.add_test(ts1, id="first", continue_on_fail=True, bin=5, softbin=50)
        interface.add_test(
            ts2,
            id="retry",
            repeat=True,
            if_failed="first",
            if_enable="RETRY_EN",
            bin=10,
            softbin=100,
            continue_on_fail=True,
            on_pass={"set_flag": "RETRY_PASSED"},
            on_fail={"set_flag": "RETRY_FAILED"},
        )
        with interface.if_flag("RETRY_FAILED"):
            interface.add_test(
                "continuity", id="third", repeat=True, bin=10, softbin=100
            )

    files = _render_smt8(tmp_path, build, "wrappers", create_limits_file=True)
    main = files["MAIN.flow"]
    assert main.count("suite continuity calls ") == 1
    assert "continuity_1" not in main
    assert (
        "        continuity.execute();\n"
        "        if (!continuity.pass) {\n"
        "            FIRST_FAILED = 1;\n"
        "        }\n"
        "        if (RETRY_EN == 1) {\n"
        "            if (FIRST_FAILED == 1) {\n"
        "                continuity.execute();\n"
        "                if (continuity.pass) {\n"
        "                    RETRY_PASSED = 1;\n"
        "                } else {\n"
        "                    RETRY_FAILED = 1;\n"
        "                }\n"
        "            } else {\n"
        "            }\n"
        "        } else {\n"
        "        }\n"
        "        if (RETRY_FAILED == 1) {\n"
        "            continuity.execute();\n"
        "        } else {\n"
        "        }\n"
    ) in main
    limits = files["Main.MAIN_Tests.csv"]
    assert "continuity,continuity,,continuity,0,0,,100" in limits
    assert "continuity_1" not in limits

    # Direct if_failed retry without outer if_enable inlines into if (!continuity.pass)
    def build_inline_retry(interface, v93k):
        ts1 = _new_suite(v93k, "continuity")
        interface.add_test(ts1, id="first", continue_on_fail=True)
        interface.add_test(ts1, id="retry", repeat=True, if_failed="first")

    inline_main = _render_smt8(tmp_path, build_inline_retry, "inline_retry")["MAIN.flow"]
    assert inline_main.count("suite continuity calls ") == 1
    assert (
        "        continuity.execute();\n"
        "        if (!continuity.pass) {\n"
        "            continuity.execute();\n"
        "        }\n"
    ) in inline_main


def test_repeated_suite_in_subflow_vs_parent_flow_and_resources(tmp_path):
    # Cross-flow repeat (declared in main, repeated in sub-flow) raises an error
    def build_cross_flow(interface, v93k):
        ts = _new_suite(v93k, "shared")
        interface.add_test(ts, id="in_main")
        with interface.group("sub"):
            interface.add_test(ts, id="in_sub", repeat=True)

    with pytest.raises(RuntimeError, match="SMT8 flow 'SUB'.*cannot repeat test suite 'shared'"):
        _render_smt8(tmp_path, build_cross_flow, "cross")

    # Undeclared repeat by string name raises an error
    def build_undeclared_str(interface, v93k):
        interface.add_test("never_declared", id="r1", repeat=True)

    with pytest.raises(RuntimeError, match="cannot repeat test suite 'never_declared'"):
        _render_smt8(tmp_path, build_undeclared_str, "undeclared_str")

    # Valid: declared in resources in MAIN, executed via repeat in MAIN; independently declared + repeated in SUB
    def build_scoped(interface, v93k):
        ts_main = _new_suite(v93k, "shared", bypass=True)
        with interface.resources():
            interface.add_test(ts_main, id="res_decl")
        with interface.loop(2, "idx"):
            interface.add_test(ts_main, id="loop_exec", repeat=True)
        with interface.group("sub"):
            ts_sub = _new_suite(v93k, "shared")
            interface.add_test(ts_sub, id="sub_first")
            interface.add_test(ts_sub, id="sub_second", repeat=True)

    files = _render_smt8(tmp_path, build_scoped, "scoped")
    main = files["MAIN.flow"]
    sub = files["SUB.flow"]
    assert main.count("suite shared calls ") == 1
    assert "            bypass = true;\n" in main
    assert "        for (idx : 1..2) {\n            shared.execute();\n        }\n" in main
    assert sub.count("suite shared calls ") == 1
    assert "bypass = true;" not in sub
    assert "        shared.execute();\n        shared.execute();\n" in sub


def test_repeated_suite_bypass_conflict_and_invalid_repeat_arg(tmp_path):
    def build_conflict(interface, v93k):
        ts1 = _new_suite(v93k, "probe", bypass=True)
        ts2 = _new_suite(v93k, "probe", bypass=False)
        interface.add_test(ts1, id="t1")
        interface.add_test(ts2, id="t2", repeat=True)

    with pytest.raises(RuntimeError, match="conflicts with the already-declared suite"):
        _render_smt8(tmp_path, build_conflict, "conflict")

    om.prog_gen.reset()
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("main", None, None, None)
    try:
        with pytest.raises(RuntimeError, match="Illegal 'repeat' value, expected a Boolean"):
            interface.add_test("probe", repeat="yes")
        with pytest.raises(RuntimeError, match="Illegal 'repeat' value, expected a Boolean"):
            interface.add_test("probe", repeat=1)
    finally:
        om.prog_gen.end_flow(refs)


def test_deterministic_output_across_repeated_renders(tmp_path):
    def build(interface, v93k):
        ts_a = _new_suite(v93k, "suite_a", bypass=True)
        ts_b = _new_suite(v93k, "suite_b")
        interface.add_test(ts_a, id="a1")
        interface.add_test(ts_b, id="b1")
        interface.add_test(ts_a, id="a2", repeat=True)
        interface.add_test(ts_b, id="b2", repeat=True)

    first = _render_smt8(tmp_path, build, "det_1")["MAIN.flow"]
    second = _render_smt8(tmp_path, build, "det_2")["MAIN.flow"]
    assert first == second
