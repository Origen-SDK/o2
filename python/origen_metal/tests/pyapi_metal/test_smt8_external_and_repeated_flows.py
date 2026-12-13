"""End-to-end tests for native SMT8 external flow calls and repeated sub-flow execution."""

import pickle
from pathlib import Path
import pytest
import origen_metal._origen_metal as om
import origen_metal.prog_gen as prog_gen


@pytest.fixture(autouse=True)
def reset_program_generator():
    """Reset global program-generation state and SMT8 options around every test."""
    om.prog_gen.reset()
    om.prog_gen.set_smt8_options(False, False, True, False, False)
    yield
    om.prog_gen.reset()
    om.prog_gen.set_smt8_options(False, False, True, False, False)


def _rel_flow_files(output_dir):
    flows_dir = Path(output_dir) / "flows"
    return sorted(
        path.relative_to(flows_dir).as_posix()
        for path in flows_dir.rglob("*.flow")
    )


def test_external_flow_calls_render_with_params_dedup_and_no_child_files(tmp_path):
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("ext_main", None, None, None)

    interface.add_test("before_test")
    prog_gen.call_external_flow(
        "common.flows.POWERDOWN",
        params={
            "$ALARM": "$ALARM",
            "timeout_ms": 10,
            "scale": 1.5,
            "enabled": True,
            "quiet": False,
            "mode": "FAST_MODE",
        },
    )
    interface.call_external_flow(
        "pkg.flows.CHILD",
        name="EXT_CHILD",
        params={
            "input.value": '"literal"',
            "if_enabled": "RUN_FLAG",
        },
        if_enable="run_child",
    )
    interface.call_external_flow(
        "common.flows.SKIPPED",
        bypass=True,
    )
    interface.add_test("after_test")
    # Second call to the same external flow reuses the single declaration
    interface.call_external_flow("common.flows.POWERDOWN")
    om.prog_gen.end_flow(refs)

    out1 = tmp_path / "run1"
    out2 = tmp_path / "run2"
    om.prog_gen.render_program_for("V93KSMT8", str(out1))
    om.prog_gen.render_program_for("V93KSMT8", str(out2))

    # Deterministic output and no child .flow files emitted
    assert _rel_flow_files(out1) == ["EXT_MAIN.flow"]
    assert _rel_flow_files(out2) == ["EXT_MAIN.flow"]

    flow1 = (out1 / "flows" / "EXT_MAIN.flow").read_text()
    flow2 = (out2 / "flows" / "EXT_MAIN.flow").read_text()
    assert flow1 == flow2

    assert flow1.count("flow POWERDOWN calls common.flows.POWERDOWN { }") == 1
    assert flow1.count("flow EXT_CHILD calls pkg.flows.CHILD { }") == 1
    assert (
        "        flow SKIPPED calls common.flows.SKIPPED {\n"
        "            bypass = true;\n"
        "        }\n"
    ) in flow1
    assert "        POWERDOWN.$ALARM = $ALARM;\n" in flow1
    assert "        POWERDOWN.timeout_ms = 10;\n" in flow1
    assert "        POWERDOWN.scale = 1.5;\n" in flow1
    assert "        POWERDOWN.enabled = true;\n" in flow1
    assert "        POWERDOWN.quiet = false;\n" in flow1
    assert "        POWERDOWN.mode = FAST_MODE;\n" in flow1
    assert flow1.count("POWERDOWN.execute();") == 2
    assert '            EXT_CHILD.input.value = "literal";\n' in flow1
    assert "            EXT_CHILD.if_enabled = RUN_FLAG;\n" in flow1
    assert "            EXT_CHILD.execute();\n" in flow1
    assert "        SKIPPED.execute();\n" in flow1


def test_external_flow_call_supports_conditions_flags_bins_o1_formatting_and_resources(
    tmp_path,
):
    om.prog_gen.set_smt8_options(False, False, False, True, False)
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("ext_opts", None, None, None)

    with interface.resources(keep_flows=True):
        interface.call_external_flow("common.flows.DECLARED_ONLY")

    interface.call_external_flow(
        "pkg.flows.CHECK",
        id="ext_check",
        params={"limit": 42},
        if_flag=["ENABLE_CHECK"],
        bin=10,
        softbin=105,
        on_fail={"set_flag": "EXT_FAIL"},
        on_pass={"set_flag": "EXT_PASS"},
    )
    with interface.if_ran("ext_check"):
        interface.log("check ran")
    with interface.if_failed("ext_check"):
        interface.log("check failed")

    om.prog_gen.end_flow(refs)
    om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))

    assert _rel_flow_files(tmp_path) == ["EXT_OPTS.flow"]
    flow = (tmp_path / "flows" / "EXT_OPTS.flow").read_text()

    assert "flow DECLARED_ONLY calls common.flows.DECLARED_ONLY { }" in flow
    assert "DECLARED_ONLY.execute();" not in flow
    assert "flow CHECK calls pkg.flows.CHECK { }" in flow
    assert "if ((ENABLE_CHECK == 1)) {" in flow
    assert "CHECK.limit = 42;" in flow
    assert "CHECK.execute();" in flow
    assert "if (CHECK.pass) {" in flow
    assert "EXT_PASS = 1;" in flow
    assert "EXT_FAIL = 1;" in flow
    assert "EXT_CHECK_FAILED = 1;" in flow
    assert "EXT_CHECK_RAN = 1;" in flow
    assert 'println("check ran");' in flow
    assert 'println("check failed");' in flow


def test_repeated_sub_flow_via_group_and_api_preserves_vars_case_and_wrappers(
    tmp_path,
):
    om.prog_gen.set_smt8_options(False, False, True, False, True)
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("rep_main", None, None, None)

    with interface.group("parent"):
        interface.add_test("check_test", id="check")
        with interface.if_passed("check"):
            with interface.group("Shared_800mV", id="shared"):
                interface.declare_input_variable("inVal")
                interface.declare_output_variable("outVal")
                interface.add_test("shared_test")
            with interface.group("skipped", bypass=True):
                interface.add_test("skipped_test")
        with interface.if_failed("check"):
            with interface.group("shared_800MV", repeat=True):
                pass
            prog_gen.repeat_sub_flow("skipped")
        # Repeat with its own condition, bin, and pass/fail handlers
        interface.repeat_sub_flow(
            "Shared_800mV",
            id="rep_custom",
            if_enable="run_again",
            bin=12,
            softbin=120,
            on_pass={"set_flag": "REP_PASSED"},
            on_fail={"set_flag": "REP_FAILED"},
        )
        with interface.if_ran("rep_custom"):
            interface.log("custom repeat ran")
        with interface.if_failed("shared"):
            interface.add_test("after_fail")
        with interface.if_passed("shared"):
            interface.add_test("after_pass")

    om.prog_gen.end_flow(refs)
    om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))

    assert _rel_flow_files(tmp_path) == [
        "REP_MAIN.flow",
        "rep_main/PARENT.flow",
        "rep_main/parent/SHARED_800MV.flow",
        "rep_main/parent/SKIPPED.flow",
    ]
    parent = (tmp_path / "flows" / "rep_main" / "PARENT.flow").read_text()
    assert (
        parent.count("flow Shared_800mV calls flows.rep_main.parent.SHARED_800MV { }")
        == 1
    )
    assert "SHARED_800MV_1" not in parent
    assert "SKIPPED_1" not in parent
    assert (
        "        flow skipped calls flows.rep_main.parent.SKIPPED {\n"
        "            bypass = true;\n"
        "        }\n"
    ) in parent
    assert parent.count("Shared_800mV.execute();") == 3
    assert parent.count("skipped.execute();") == 2
    assert parent.count("Shared_800mV.inVal = inVal;") == 3
    assert parent.count("outVal = Shared_800mV.outVal;") == 3
    # Inherited result flags reset before the plain repeat
    assert (
        "            SHARED_PASSED = -1;\n"
        "            SHARED_FAILED = -1;\n"
        "            Shared_800mV.inVal = inVal;\n"
        "            Shared_800mV.execute();\n"
        "            outVal = Shared_800mV.outVal;\n"
        "            if (Shared_800mV.pass) {\n"
        "                SHARED_PASSED = 1;\n"
        "            } else {\n"
        "                SHARED_FAILED = 1;\n"
        "            }\n"
    ) in parent
    # Custom repeat wrappers preserved
    assert "if (RUN_AGAIN == 1) {" in parent
    assert "REP_PASSED = 1;" in parent
    assert "addBin(120);" in parent
    assert "REP_FAILED = 1;" in parent
    assert "REP_CUSTOM_RAN = 1;" in parent


def test_repeated_sub_flow_o1_formatting_and_kept_resources_flow(tmp_path):
    om.prog_gen.set_smt8_options(False, False, False, True, False)
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("o1_rep", None, None, None)

    with interface.resources(keep_flows=True):
        with interface.group("shared", id="shared"):
            interface.declare_input_variable("vIn")
            interface.declare_output_variable("vOut")
            interface.add_test("shared_test")

    with interface.group("shared", repeat=True, if_enable="run_shared"):
        pass

    with interface.if_failed("shared"):
        interface.add_test("after_fail")

    om.prog_gen.end_flow(refs)
    om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))

    assert _rel_flow_files(tmp_path) == ["O1_REP.flow", "o1_rep/SHARED.flow"]
    flow = (tmp_path / "flows" / "O1_REP.flow").read_text()
    assert flow.count("flow SHARED calls flows.o1_rep.SHARED { }") == 1
    assert flow.count("SHARED.execute();") == 1
    assert "// SHARED sub-flow input variables\n" in flow
    assert "SHARED.vIn = vIn;\n" in flow
    assert "// SHARED sub-flow output variables\n" in flow
    assert "vOut = SHARED.vOut;\n" in flow
    assert "SHARED_FAILED = -1;" in flow
    assert "if (!SHARED.pass) {" in flow
    assert "SHARED_FAILED = 1;" in flow


def test_sub_flow_declared_when_passed_is_repeated_when_failed_after_a_bin(tmp_path):
    """The bin puts the test's failed branch ahead of its passed one, which declares the
    sub-flow that the failed branch repeats"""
    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(8)
    refs = om.prog_gen.start_new_flow("bin_rep", None, None, None)
    interface.add_test(v93k.new_test_suite("check_test"), id="check", bin=10)
    with interface.if_passed("check"):
        with interface.group("shared"):
            interface.add_test("shared_test")
    with interface.if_failed("check"):
        with interface.group("shared", repeat=True):
            pass
    om.prog_gen.end_flow(refs)
    om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))

    assert _rel_flow_files(tmp_path) == ["BIN_REP.flow", "bin_rep/SHARED.flow"]
    flow = (tmp_path / "flows" / "BIN_REP.flow").read_text()
    assert flow.count("flow SHARED calls flows.bin_rep.SHARED { }") == 1
    assert (
        "        check_test.execute();\n"
        "        if (check_test.pass) {\n"
        "            SHARED.execute();\n"
        "        } else {\n"
        "            SHARED.execute();\n"
        "        }\n"
    ) in flow


def test_repeat_group_context_is_exception_safe(tmp_path):
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("exc_safe", None, None, None)

    with interface.group("shared"):
        interface.log("ok")

    with pytest.raises(RuntimeError, match="boom"):
        with interface.group("shared", repeat=True, if_flag="enabled"):
            raise RuntimeError("boom")

    om.prog_gen.end_flow(refs)
    # AST must remain balanced and render cleanly
    om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))
    flow = (tmp_path / "flows" / "EXC_SAFE.flow").read_text()
    assert flow.count("SHARED.execute();") == 2


def test_external_and_repeated_flow_validation_and_error_cases(tmp_path):
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("err_flow", None, None, None)
    with interface.group("shared"):
        interface.log("ok")

    with pytest.raises(ValueError, match="External flow path"):
        prog_gen.call_external_flow("pkg/flows/CHILD")
    with pytest.raises(ValueError, match="External flow name"):
        prog_gen.call_external_flow("pkg.flows.CHILD", name="BAD-NAME")
    with pytest.raises(ValueError, match="External flow parameter name"):
        prog_gen.call_external_flow("pkg.flows.CHILD", params={"BAD-PARAM": 1})
    with pytest.raises(TypeError, match="External flow params must be a dict"):
        prog_gen.call_external_flow("pkg.flows.CHILD", params=[("a", 1)])
    with pytest.raises(TypeError, match="External flow parameter values"):
        prog_gen.call_external_flow("pkg.flows.CHILD", params={"x": [1, 2]})
    with pytest.raises(ValueError, match="non-empty single-line"):
        prog_gen.call_external_flow("pkg.flows.CHILD", params={"x": "a\nb"})
    with pytest.raises(ValueError, match="must be finite"):
        prog_gen.call_external_flow("pkg.flows.CHILD", params={"x": float("nan")})
    with pytest.raises(ValueError, match="unsupported flow option"):
        prog_gen.call_external_flow("pkg.flows.CHILD", bogus_opt=1)
    with pytest.raises(ValueError, match="does not accept bypass=True"):
        prog_gen.repeat_sub_flow("shared", bypass=True)
    with pytest.raises(TypeError, match="expected a Boolean"):
        prog_gen.repeat_sub_flow("shared", bypass="no")
    with pytest.raises(ValueError, match="does not accept bypass=True"):
        with interface.group("shared", repeat=True, bypass=True):
            pass
    with pytest.raises(TypeError, match="expected a Boolean"):
        with interface.group("shared", repeat=True, bypass="no"):
            pass
    with interface.group("shared", repeat=True, bypass=False):
        pass
    with interface.group("shared", repeat=True, bypass=None):
        pass
    with pytest.raises(TypeError, match="expected a Boolean"):
        with interface.group("shared", repeat="yes"):
            pass

    # Undeclared sub-flow repeat fails at render time
    prog_gen.repeat_sub_flow("never_declared")
    om.prog_gen.end_flow(refs)

    with pytest.raises(RuntimeError, match="never_declared.*no sub-flow or flow group with that name"):
        om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))


def test_repeat_sub_flow_enforces_flow_scope_and_empty_body(tmp_path):
    interface = om.interface.PyInterface()

    # Sub-flow declared in child cannot be repeated in parent
    refs = om.prog_gen.start_new_flow("scope_main", None, None, None)
    with interface.group("child"):
        with interface.group("inner"):
            interface.log("inner")
    prog_gen.repeat_sub_flow("inner")
    om.prog_gen.end_flow(refs)

    with pytest.raises(RuntimeError, match="no sub-flow or flow group with that name"):
        om.prog_gen.render_program_for("V93KSMT8", str(tmp_path / "scope"))

    # Non-empty body inside group(..., repeat=True) fails cleanly
    om.prog_gen.reset()
    refs = om.prog_gen.start_new_flow("body_main", None, None, None)
    with interface.group("shared"):
        interface.log("ok")
    with interface.group("shared", repeat=True):
        interface.log("disallowed")
    om.prog_gen.end_flow(refs)

    with pytest.raises(RuntimeError, match="cannot contain tests, sub-flows"):
        om.prog_gen.render_program_for("V93KSMT8", str(tmp_path / "body"))


@pytest.mark.parametrize("tester", ["V93KSMT7", "ULTRAFLEX"])
def test_external_and_repeated_flows_rejected_on_non_smt8_and_gated_by_tester_eq(
    tmp_path, tester
):
    # Direct external flow call errors on SMT7. UltraFLEX calls the flow sheet that it names,
    # which takes no parameters.
    refs = om.prog_gen.start_new_flow("bad_ext", None, None, None)
    if tester == "ULTRAFLEX":
        prog_gen.call_external_flow("Flow_powerdown", params={"timeout_ms": 5})
    else:
        prog_gen.call_external_flow("pkg.flows.POWERDOWN")
    om.prog_gen.end_flow(refs)
    with pytest.raises(
        RuntimeError,
        match=(
            "a call opcode takes only the flow sheet's name"
            if tester == "ULTRAFLEX"
            else "only supported for V93KSMT8"
        ),
    ):
        om.prog_gen.render_program_for(tester, str(tmp_path / "ext"))
    if tester == "ULTRAFLEX":
        om.prog_gen.reset()
        refs = om.prog_gen.start_new_flow("ext", None, None, None)
        prog_gen.call_external_flow("Flow_powerdown")
        om.prog_gen.end_flow(refs)
        om.prog_gen.render_program_for(tester, str(tmp_path / "call"))
        flow = (tmp_path / "call" / "ext_flow.txt").read_text()
        assert "\tcall\tFlow_powerdown\t" in flow

    # Direct repeated sub-flow on unsupported tester errors
    om.prog_gen.reset()
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("bad_rep", None, None, None)
    with interface.group("sub"):
        interface.log("hi")
    prog_gen.repeat_sub_flow("sub")
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="only supported for V93KSMT8"):
        om.prog_gen.render_program_for(tester, str(tmp_path / "rep"))

    # Wrapped in start_eq_block(["V93KSMT8"]), non-SMT8 renders cleanly
    om.prog_gen.reset()
    refs = om.prog_gen.start_new_flow("gated", None, None, None)
    eq_ref, _ = om.prog_gen.start_eq_block(["V93KSMT8"])
    prog_gen.call_external_flow("pkg.flows.POWERDOWN")
    om.prog_gen.end_eq_block(eq_ref)
    om.prog_gen.end_flow(refs)
    om.prog_gen.render_program_for(tester, str(tmp_path / "gated"))


def test_ast_pickle_remains_backwards_compatible():
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("pickle_flow", None, None, None)
    with interface.group("sub"):
        interface.log("ok")
    prog_gen.call_external_flow("pkg.flows.POWERDOWN", params={"timeout_ms": 5})
    prog_gen.repeat_sub_flow("sub")
    om.prog_gen.end_flow(refs)

    unpickled = pickle.loads(bytes(om.prog_gen.ast()))
    assert isinstance(unpickled, dict)
    assert "flow_call" not in unpickled
    assert unpickled["attrs"] == ("Flow", "pickle_flow")
    for child in unpickled["children"]:
        assert "flow_call" not in child
    children_attrs = [child["attrs"] for child in unpickled["children"]]
    assert ("SubFlow", ["POWERDOWN", None]) in children_attrs
    assert ("SubFlow", ["sub", None]) in children_attrs


def test_external_flow_param_variables_route_from_parent_to_nested_sub_flow(tmp_path):
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("param_routing")
    interface.set_variable("vdd", "1.0")
    with interface.group("caller"):
        interface.call_external_flow(
            "pkg.flows.Configure",
            params={"voltage": "vdd"},
        )
    om.prog_gen.end_flow(refs)
    om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))

    parent_flow = (tmp_path / "flows" / "PARAM_ROUTING.flow").read_text()
    caller_flow = (tmp_path / "flows" / "param_routing" / "CALLER.flow").read_text()
    assert "    in vdd = -1;\n" in parent_flow
    assert "        CALLER.vdd = vdd;\n" in parent_flow
    assert "    in vdd = -1;\n" in caller_flow
    assert "        Configure.voltage = vdd;\n" in caller_flow


def test_numbered_repeat_sub_flow_modifying_guard_reevaluates_condition(tmp_path):
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("numbered_repeat")
    interface.set_flag("READY", True)
    with interface.group("check"):
        interface.log("first")
    with interface.group("check"):
        interface.set_flag("READY", False)
    with interface.if_flag("READY"):
        interface.repeat_sub_flow("CHECK_1")
    with interface.unless_flag("READY"):
        interface.set_flag("FALLBACK", True)
    om.prog_gen.end_flow(refs)
    om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))

    flow = (tmp_path / "flows" / "NUMBERED_REPEAT.flow").read_text()
    assert (
        "        if (READY == 1) {\n"
        "            CHECK_1.execute();\n"
        "            READY = CHECK_1.READY;\n"
        "        } else {\n"
        "        }\n"
        "        if (READY == 1) {\n"
        "        } else {\n"
        "            FALLBACK = 1;\n"
        "        }\n"
    ) in flow
    assert flow.count("if (READY == 1)") == 2


def test_declaration_only_and_bypassed_external_flows_do_not_set_ran_flags(tmp_path):
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("ext_ran_semantics")
    with interface.resources(keep_flows=True):
        interface.call_external_flow(
            "pkg.flows.DECLARE_ONLY",
            name="DECLARE_ONLY",
            id="declare_only",
        )
    interface.call_external_flow(
        "pkg.flows.SKIP_EXT",
        name="SKIP_EXT",
        bypass=True,
        id="skip_ext",
    )
    interface.call_external_flow(
        "pkg.flows.EXEC_CALL",
        name="EXEC_CALL",
        id="exec_call",
    )
    with interface.if_ran("declare_only"):
        interface.set_flag("DECL_SEEN", True)
    with interface.if_ran("skip_ext"):
        interface.set_flag("SKIP_SEEN", True)
    with interface.if_ran("exec_call"):
        interface.set_flag("EXEC_SEEN", True)
    om.prog_gen.end_flow(refs)
    om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))

    flow = (tmp_path / "flows" / "EXT_RAN_SEMANTICS.flow").read_text()
    assert "flow DECLARE_ONLY calls pkg.flows.DECLARE_ONLY { }" in flow
    assert "DECLARE_ONLY.execute();" not in flow
    assert "DECLARE_ONLY_RAN = 1;" not in flow
    assert "flow SKIP_EXT calls pkg.flows.SKIP_EXT {\n            bypass = true;\n        }" in flow
    assert "        SKIP_EXT.execute();\n" in flow
    assert "SKIP_EXT_RAN = 1;" not in flow
    assert "        EXEC_CALL.execute();\n        EXEC_CALL_RAN = 1;\n" in flow
    assert "if (DECLARE_ONLY_RAN == 1)" in flow
    assert "if (SKIP_EXT_RAN == 1)" in flow
    assert "if (EXEC_CALL_RAN == 1)" in flow


def test_external_flow_dollar_prefixed_param_routes_from_parent_to_nested_sub_flow(
    tmp_path,
):
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("dollar_param_routing")
    interface.set_flag("$ALARM", True)
    with interface.group("caller"):
        interface.call_external_flow(
            "pkg.flows.POWERDOWN",
            params={"$ALARM": "$ALARM"},
        )
    om.prog_gen.end_flow(refs)
    om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))

    parent_flow = (tmp_path / "flows" / "DOLLAR_PARAM_ROUTING.flow").read_text()
    caller_flow = (tmp_path / "flows" / "dollar_param_routing" / "CALLER.flow").read_text()
    assert "in ALARM" not in parent_flow
    assert "CALLER.ALARM" not in parent_flow
    assert "        CALLER.$ALARM = $ALARM;\n" in parent_flow
    assert "in ALARM" not in caller_flow
    assert "    in $ALARM = -1;\n" in caller_flow
    assert "        POWERDOWN.$ALARM = $ALARM;\n" in caller_flow
