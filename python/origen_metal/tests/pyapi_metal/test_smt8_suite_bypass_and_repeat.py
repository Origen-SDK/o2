"""End-to-end tests for native SMT8 suite bypass and repeated-suite execution."""

import json
import pickle
from pathlib import Path
import pytest
import origen_metal._origen_metal as om


@pytest.fixture(autouse=True)
def reset_program_generator(tmp_path):
    """Reset global program-generation state and load a temporary SMT8 test template."""
    template_dir = tmp_path / "templates" / "v93ksmt8" / "sample_lib"
    template_dir.mkdir(parents=True)
    smt7_template_dir = tmp_path / "templates" / "v93ksmt7" / "sample_lib"
    smt7_template_dir.mkdir(parents=True)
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
    (template_dir / "repeat_param_test.json").write_text(
        json.dumps(
            {
                "class_name": "sample_lib.RepeatParamTest",
                "parameter_list": {
                    "repeat": "Int",
                    "pinList": "String",
                },
            }
        ),
        encoding="utf-8",
    )
    (smt7_template_dir / "sample_test.json").write_text(
        json.dumps(
            {
                "class_name": "sample_lib.SampleTest",
                "parameter_list": {
                    "pinList": "String",
                },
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


def _render_smt8(
    tmp_path,
    build_fn,
    out_name="out",
    create_limits_file=False,
    o1_formatting=False,
    emit_suite_bypass=True,
):
    """Render the flow built by build_fn for SMT8. With emit_suite_bypass=None the option is not
    given, so it takes its default."""
    om.prog_gen.reset()
    if emit_suite_bypass is None:
        om.prog_gen.set_smt8_options(create_limits_file, False, True, o1_formatting, False)
    else:
        om.prog_gen.set_smt8_options(
            create_limits_file,
            False,
            True,
            o1_formatting,
            False,
            emit_suite_bypass=emit_suite_bypass,
        )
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


def _render_smt7(tmp_path, build_fn, out_name="out_smt7"):
    om.prog_gen.reset()
    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(7)
    refs = om.prog_gen.start_new_flow("main", None, None, None)
    try:
        build_fn(interface, v93k)
    finally:
        om.prog_gen.end_flow(refs)
    out_dir = tmp_path / out_name
    files = om.prog_gen.render_program_for("V93KSMT7", str(out_dir))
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


@pytest.mark.parametrize("emit_suite_bypass", [None, False])
def test_suite_bypass_is_only_rendered_when_emit_suite_bypass_is_enabled(tmp_path, emit_suite_bypass):
    def build_bypassed(interface, v93k):
        ts = _new_suite(v93k, "vdd_check", bypass=True)
        interface.add_test(ts, id="t_vdd")
        ts_attr = _new_suite(v93k, "empty_check", template="empty_test")
        ts_attr.bypass = True
        interface.add_test(ts_attr, id="t_empty")

    flow = _render_smt8(tmp_path, build_bypassed, "off", emit_suite_bypass=emit_suite_bypass)["MAIN.flow"]
    assert "bypass = true;" not in flow
    assert "        suite empty_check calls sample_lib.EmptyTest {\n        }\n" in flow
    emitted = _render_smt8(tmp_path, build_bypassed, "on")["MAIN.flow"]
    assert emitted.count("bypass = true;") == 2


def test_default_duplicate_suites_remain_unchanged_without_repeat(tmp_path):
    def build_default(interface, v93k):
        ts1 = _new_suite(v93k, "probe")
        ts2 = _new_suite(v93k, "probe")
        interface.add_test(ts1, id="t1")
        interface.add_test(ts2, id="t2")

    default_main = _render_smt8(tmp_path, build_default, "default")["MAIN.flow"]

    assert "suite probe calls sample_lib.SampleTest {" in default_main
    assert "suite probe_1 calls sample_lib.SampleTest {" in default_main
    assert "        probe.execute();\n        probe_1.execute();\n" in default_main


def test_template_repeat_param_and_existing_add_test_kwargs_preserved(tmp_path):
    def build_template_repeat(interface, v93k):
        tm = v93k.new_test_method("repeat_param_test", "sample_lib", repeat=5, pinList="VDD")
        ts = v93k.new_test_suite("repeat_param_suite")
        ts.test_method = tm
        interface.add_test(ts, id="t_repeat_param", repeat=1)
        # Unused repeat kwarg on string add_test continues to be accepted
        interface.add_test("probe_str", id="t_str", repeat=1)

    main = _render_smt8(tmp_path, build_template_repeat, "template_repeat")["MAIN.flow"]
    assert "            repeat = 5;\n" in main
    assert "            pinList = \"VDD\";\n" in main
    assert "        repeat_param_suite.execute();\n" in main
    assert "        probe_str.execute();\n" in main


def test_existing_add_test_on_pass_preserves_legacy_branch(tmp_path):
    def build(interface, v93k):
        ts = _new_suite(v93k, "probe")
        interface.add_test(ts, id="p1", on_pass={"set_flag": "PASSED"})

    main = _render_smt8(tmp_path, build, "legacy_on_pass")["MAIN.flow"]
    assert (
        "        probe.execute();\n"
        "        if (!probe.pass) {\n"
        "            PASSED = 1;\n"
        "        }\n"
    ) in main


def test_repeated_suite_on_pass_attaches_to_passing_result(tmp_path):
    def build(interface, v93k):
        ts = _new_suite(v93k, "probe")
        interface.add_test(ts, id="p0")
        interface.repeat_test(ts, id="r_obj", on_pass={"set_flag": "OBJ_PASSED"})
        interface.repeat_test("probe", id="r_name", on_pass={"set_flag": "NAME_PASSED"})

    main = _render_smt8(tmp_path, build, "repeat_on_pass")["MAIN.flow"]
    assert main.count("suite probe calls ") == 1
    assert (
        "        probe.execute();\n"
        "        probe.execute();\n"
        "        if (probe.pass) {\n"
        "            OBJ_PASSED = 1;\n"
        "        }\n"
        "        probe.execute();\n"
        "        if (probe.pass) {\n"
        "            NAME_PASSED = 1;\n"
        "        }\n"
    ) in main


def test_repeated_suite_deduplication_same_object_new_object_and_name(tmp_path):
    def build(interface, v93k):
        ts1 = _new_suite(v93k, "probe")
        ts2 = _new_suite(v93k, "probe")
        ts3 = _new_suite(v93k, "probe")
        interface.add_test(ts1, id="t1")
        interface.repeat_test(ts1, id="t2")
        interface.repeat_test(ts2, id="t3")
        interface.repeat_test("probe", id="t4")
        # Non-repeat after repeats gets probe_1 with no skipped index, and repeating ts3 runs probe_1
        interface.add_test(ts3, id="t5")
        interface.repeat_test(ts3, id="t6")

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
        interface.repeat_test(
            ts2,
            id="retry",
            if_failed="first",
            if_enable="RETRY_EN",
            bin=10,
            softbin=100,
            continue_on_fail=True,
            on_fail={"set_flag": "RETRY_FAILED"},
        )
        with interface.if_passed("retry"):
            interface.set_flag("RETRY_OK", True)
        with interface.if_flag("RETRY_FAILED"):
            interface.repeat_test(
                "continuity", id="third", bin=10, softbin=100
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
        "        if (RETRY_PASSED == 1) {\n"
        "            RETRY_OK = 1;\n"
        "        } else {\n"
        "        }\n"
        "        if (RETRY_FAILED == 1) {\n"
        "            continuity.execute();\n"
        "        } else {\n"
        "        }\n"
    ) in main
    limits = files["Main.MAIN_Tests.csv"]
    assert "continuity,continuity,,continuity,,,,100" in limits
    assert "continuity_1" not in limits

    # Direct if_failed retry without outer if_enable inlines into if (!continuity.pass)
    def build_inline_retry(interface, v93k):
        ts1 = _new_suite(v93k, "continuity")
        interface.add_test(ts1, id="first", continue_on_fail=True)
        interface.repeat_test(ts1, id="retry", if_failed="first")

    inline_main = _render_smt8(tmp_path, build_inline_retry, "inline_retry")["MAIN.flow"]
    assert inline_main.count("suite continuity calls ") == 1
    assert (
        "        continuity.execute();\n"
        "        if (!continuity.pass) {\n"
        "            continuity.execute();\n"
        "        }\n"
    ) in inline_main


def test_repeated_suite_raw_ast_preserves_existing_test_tags(tmp_path):
    om.prog_gen.reset()
    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(8)
    refs = om.prog_gen.start_new_flow("main", None, None, None)
    try:
        ts = _new_suite(v93k, "probe")
        interface.add_test(ts, id="t1")
        interface.repeat_test(ts, id="t2", number=200, softbin=60)
        interface.repeat_test("probe", id="t3", number=200, softbin=60)
    finally:
        om.prog_gen.end_flow(refs)
    raw_ast = pickle.loads(bytes(om.prog_gen.ast()))

    tags = []

    def walk(node):
        assert set(node.keys()) == {"attrs", "info", "meta", "children"}
        attrs = node["attrs"]
        if isinstance(attrs, tuple) and attrs:
            tags.append(attrs[0])
        elif isinstance(attrs, str):
            tags.append(attrs)
        for child in node.get("children", []):
            walk(child)

    walk(raw_ast)
    assert tags.count("Test") == 2
    assert tags.count("TestStr") == 1
    assert "RepeatTest" not in tags
    assert "RepeatTestStr" not in tags


def test_repeated_suite_limits_match_for_name_and_object_and_reject_conflicts(tmp_path):
    def build(interface, v93k):
        ts = _new_suite(v93k, "probe")
        ts.pattern = "pat_a"
        ts.set_lo_limit(2)
        ts.set_hi_limit(10)
        interface.add_test(ts, id="t1")
        interface.repeat_test(ts, id="t_obj", bin=5)
        interface.repeat_test("probe", id="t_name", bin=5)

    files = _render_smt8(tmp_path, build, "limits_parity", create_limits_file=True)
    limits_lines = files["Main.MAIN_Tests.csv"].splitlines()
    assert limits_lines[2] == "probe,probe,,probe,2,10,,"
    assert limits_lines[3] == "probe,probe,,probe,2,10,,5"
    assert limits_lines[4] == "probe,probe,,probe,2,10,,5"

    # Conflicting pattern on a separate same-name object is rejected
    def build_bad_pattern(interface, v93k):
        ts1 = _new_suite(v93k, "probe")
        ts1.pattern = "pat_a"
        ts1.set_lo_limit(2)
        ts1.set_hi_limit(10)
        ts2 = _new_suite(v93k, "probe")
        ts2.pattern = "pat_b"
        ts2.set_lo_limit(2)
        ts2.set_hi_limit(10)
        interface.add_test(ts1, id="t1")
        interface.repeat_test(ts2, id="t2")

    with pytest.raises(RuntimeError, match="sets pattern = 'pat_b'.*conflicts"):
        _render_smt8(tmp_path, build_bad_pattern, "bad_pattern", create_limits_file=True)

    # Conflicting limits on a separate same-name object is rejected
    def build_bad_limits(interface, v93k):
        ts1 = _new_suite(v93k, "probe")
        ts1.set_lo_limit(2)
        ts1.set_hi_limit(10)
        ts2 = _new_suite(v93k, "probe")
        ts2.set_lo_limit(3)
        ts2.set_hi_limit(10)
        interface.add_test(ts1, id="t1")
        interface.repeat_test(ts2, id="t2")

    with pytest.raises(RuntimeError, match="low limit that conflicts"):
        _render_smt8(tmp_path, build_bad_limits, "bad_limits", create_limits_file=True)

    # Conflicting test-method parameter on a separate same-name object is rejected
    def build_bad_tm_param(interface, v93k):
        ts1 = _new_suite(v93k, "probe", pin_list="VDD")
        ts2 = _new_suite(v93k, "probe", pin_list="VSS")
        interface.add_test(ts1, id="t1")
        interface.repeat_test(ts2, id="t2")

    with pytest.raises(RuntimeError, match="test method parameters that conflict"):
        _render_smt8(tmp_path, build_bad_tm_param, "bad_tm_param")


def test_repeated_suite_continue_on_fail_and_per_run_overrides_parity(tmp_path):
    def build(interface, v93k):
        ts = _new_suite(v93k, "probe")
        ts.number = 100
        ts.set_lo_limit(2)
        ts.set_hi_limit(10)
        interface.add_test(ts, id="decl")
        # continue_on_fail=True suppresses failure bin/softbin for both object and name repeats
        interface.repeat_test(ts, id="cof_obj", bin=7, softbin=70, continue_on_fail=True)
        interface.repeat_test("probe", id="cof_name", bin=7, softbin=70, continue_on_fail=True)
        # standalone softbin with continue_on_fail=True is also suppressed for both forms
        interface.repeat_test(ts, id="cof_sb_obj", softbin=60, continue_on_fail=True)
        interface.repeat_test("probe", id="cof_sb_name", softbin=60, continue_on_fail=True)
        # per-run number override differs from declared 100 for both forms
        interface.repeat_test(ts, id="num_obj", number=200)
        interface.repeat_test("probe", id="num_name", number=200)
        # standalone softbin without hard bin for both forms
        interface.repeat_test(ts, id="sb_obj", softbin=60)
        interface.repeat_test("probe", id="sb_name", softbin=60)
        # explicit bin + softbin without continue_on_fail for both forms
        interface.repeat_test(ts, id="bin_obj", bin=7, softbin=70)
        interface.repeat_test("probe", id="bin_name", bin=7, softbin=70)

    files = _render_smt8(tmp_path, build, "per_run_parity", create_limits_file=True)
    limits_lines = files["Main.MAIN_Tests.csv"].splitlines()
    assert limits_lines[2] == "probe,probe,100,probe,2,10,,"
    assert limits_lines[3] == "probe,probe,100,probe,2,10,,"
    assert limits_lines[4] == "probe,probe,100,probe,2,10,,"
    assert limits_lines[5] == "probe,probe,100,probe,2,10,,"
    assert limits_lines[6] == "probe,probe,100,probe,2,10,,"
    assert limits_lines[7] == "probe,probe,200,probe,2,10,,"
    assert limits_lines[8] == "probe,probe,200,probe,2,10,,"
    assert limits_lines[9] == "probe,probe,100,probe,2,10,,60"
    assert limits_lines[10] == "probe,probe,100,probe,2,10,,60"
    assert limits_lines[11] == "probe,probe,100,probe,2,10,,70"
    assert limits_lines[12] == "probe,probe,100,probe,2,10,,70"


def test_smt7_resources_same_name_repeat_preserves_both_suites(tmp_path):
    def build_normal(interface, v93k):
        ts1 = _new_suite(v93k, "probe")
        ts1.pattern = "pat_a"
        ts2 = _new_suite(v93k, "probe")
        ts2.pattern = "pat_b"
        with interface.resources():
            interface.add_test(ts1, id="r1")
            interface.add_test(ts2, id="r2")

    def build_repeat(interface, v93k):
        ts1 = _new_suite(v93k, "probe")
        ts1.pattern = "pat_a"
        ts2 = _new_suite(v93k, "probe")
        ts2.pattern = "pat_b"
        with interface.resources():
            interface.add_test(ts1, id="r1")
            interface.repeat_test(ts2, id="r2")

    normal_files = _render_smt7(tmp_path, build_normal, "smt7_normal")
    repeat_files = _render_smt7(tmp_path, build_repeat, "smt7_repeat")
    normal_tf = normal_files["main.tf"]
    repeat_tf = repeat_files["main.tf"]
    assert "pat_a" in normal_tf and "pat_b" in normal_tf
    assert repeat_tf == normal_tf


def test_repeated_suite_in_subflow_vs_parent_flow_and_resources(tmp_path):
    # Cross-flow repeat (declared in main, repeated in sub-flow) raises an error
    def build_cross_flow(interface, v93k):
        ts = _new_suite(v93k, "shared")
        interface.add_test(ts, id="in_main")
        with interface.group("sub"):
            interface.repeat_test(ts, id="in_sub")

    with pytest.raises(RuntimeError, match="SMT8 flow 'SUB'.*cannot repeat test suite 'shared'"):
        _render_smt8(tmp_path, build_cross_flow, "cross")

    # Undeclared repeat by string name raises an error
    def build_undeclared_str(interface, v93k):
        interface.repeat_test("never_declared", id="r1")

    with pytest.raises(RuntimeError, match="cannot repeat test suite 'never_declared'"):
        _render_smt8(tmp_path, build_undeclared_str, "undeclared_str")

    # Valid: declared in resources in MAIN, executed via repeat in MAIN; independently declared + repeated in SUB
    def build_scoped(interface, v93k):
        ts_main = _new_suite(v93k, "shared", bypass=True)
        with interface.resources():
            interface.add_test(ts_main, id="res_decl")
        with interface.loop(2, "idx"):
            interface.repeat_test(ts_main, id="loop_exec")
        with interface.group("sub"):
            ts_sub = _new_suite(v93k, "shared")
            interface.add_test(ts_sub, id="sub_first")
            interface.repeat_test(ts_sub, id="sub_second")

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
        interface.repeat_test(ts2, id="t2")

    with pytest.raises(RuntimeError, match="conflicts with the already-declared suite"):
        _render_smt8(tmp_path, build_conflict, "conflict")

    om.prog_gen.reset()
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("main", None, None, None)
    try:
        with pytest.raises(RuntimeError, match="repeat_test must be given a valid test object, or a String"):
            interface.repeat_test(123)
    finally:
        om.prog_gen.end_flow(refs)


def test_deterministic_output_across_repeated_renders(tmp_path):
    def build(interface, v93k):
        ts_a = _new_suite(v93k, "suite_a", bypass=True)
        ts_b = _new_suite(v93k, "suite_b")
        interface.add_test(ts_a, id="a1")
        interface.add_test(ts_b, id="b1")
        interface.repeat_test(ts_a, id="a2")
        interface.repeat_test(ts_b, id="b2")

    first = _render_smt8(tmp_path, build, "det_1")["MAIN.flow"]
    second = _render_smt8(tmp_path, build, "det_2")["MAIN.flow"]
    assert first == second


@pytest.mark.parametrize("use_name", [False, True])
@pytest.mark.parametrize("guard_kw", ["if_expr", "unless_expr"])
def test_matching_suite_result_guards_reevaluated_after_repeat(tmp_path, use_name, guard_kw):
    def build(interface, v93k):
        probe = _new_suite(v93k, "probe")
        later = _new_suite(v93k, "later")
        interface.add_test(probe, id="p1")
        target = "probe" if use_name else probe
        repeat_kwargs = {"id": "p2", "continue_on_fail": True, guard_kw: "probe.pass"}
        later_kwargs = {"id": "l1", guard_kw: "probe.pass"}
        interface.repeat_test(target, **repeat_kwargs)
        interface.add_test(later, **later_kwargs)

    label = "name_{}".format(guard_kw) if use_name else "obj_{}".format(guard_kw)
    flow = _render_smt8(tmp_path, build, "match_guard_{}".format(label))["MAIN.flow"]
    assert flow.count("suite probe calls ") == 1
    assert flow.count("suite later calls ") == 1
    guard_marker = "if (probe.pass) {"
    assert flow.count(guard_marker) == 2
    first_guard = flow.index(guard_marker)
    second_guard = flow.index(guard_marker, first_guard + len(guard_marker))
    first_body = flow[first_guard:second_guard]
    second_body = flow[second_guard:]
    assert "probe.execute();" in first_body
    assert "later.execute();" not in first_body
    assert "later.execute();" in second_body
    if guard_kw == "unless_expr":
        assert "} else {\n            probe.execute();" in first_body
        assert "} else {\n            later.execute();" in second_body
    else:
        assert "if (probe.pass) {\n            probe.execute();" in first_body
        assert "if (probe.pass) {\n            later.execute();" in second_body


def test_matching_suite_result_guards_still_combine_for_unrelated_suites(tmp_path):
    def build(interface, v93k):
        probe = _new_suite(v93k, "probe")
        other = _new_suite(v93k, "other")
        later = _new_suite(v93k, "later")
        interface.add_test(probe, id="p1")
        interface.add_test(other, id="o1", if_expr="probe.pass")
        interface.add_test(later, id="l1", if_expr="probe.pass")

    flow = _render_smt8(tmp_path, build, "match_guard_unrelated")["MAIN.flow"]
    assert flow.count("if (probe.pass) {") == 1
    guard = flow[flow.index("if (probe.pass) {"):]
    assert "other.execute();" in guard
    assert "later.execute();" in guard


@pytest.mark.parametrize("use_name", [False, True])
@pytest.mark.parametrize("bad_kwargs,err_pattern", [
    ({"on_pass": {"unknown": "VALUE"}}, "Illegal key in 'on_pass' Dict 'unknown'"),
    ({"on_pass": "NOT_A_DICT"}, "Illegal 'on_pass' value, expected a Dict"),
    ({"on_pass": {1: "VALUE"}}, "Illegal key in 'on_pass' Dict, expected a String"),
    ({"on_pass": {"set_flag": 123}}, "Illegal value for set_flag, expected a String"),
    (
        {"if_expr": "probe.pass", "on_pass": {"unknown": "VALUE"}},
        "Illegal key in 'on_pass' Dict 'unknown'",
    ),
    ({"on_fail": {"unknown": "VALUE"}}, "Illegal key in 'on_fail' Dict 'unknown'"),
])
def test_invalid_repeat_result_payload_leaves_flow_ast_clean(
    tmp_path, use_name, bad_kwargs, err_pattern
):
    def build(interface, v93k):
        probe = _new_suite(v93k, "probe")
        later = _new_suite(v93k, "later")
        interface.add_test(probe, id="p1")
        target = "probe" if use_name else probe
        with pytest.raises(RuntimeError, match=err_pattern):
            interface.repeat_test(target, id="bad_rep", **bad_kwargs)
        interface.add_test(later, id="l1")

    flow = _render_smt8(tmp_path, build, "invalid_repeat_payload")["MAIN.flow"]
    assert flow.count("suite probe calls ") == 1
    assert flow.count("suite later calls ") == 1
    assert flow.count("probe.execute();") == 1
    assert flow.count("later.execute();") == 1
    assert "if (probe.pass)" not in flow
    assert "if (!probe.pass)" not in flow
    assert "        probe.execute();\n        later.execute();\n" in flow
