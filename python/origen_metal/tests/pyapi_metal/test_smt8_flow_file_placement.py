"""Tests for native V93K SMT8 flow file placement, naming, empty-flow suppression,
custom flow_path, and calls_package_prefix options."""

from pathlib import Path
import pytest
import origen_metal._origen_metal as om
from origen_metal import prog_gen


@pytest.fixture(autouse=True)
def reset_program_generator():
    """Reset global program-generation state and SMT8 options around every test."""
    om.prog_gen.reset()
    om.prog_gen.set_smt8_options(False, False)
    yield
    om.prog_gen.reset()
    om.prog_gen.set_smt8_options(True, True)


def _rel_flow_files(root: Path, base: str = "flows"):
    flows_dir = root / base
    if not flows_dir.exists():
        return []
    return sorted(
        p.relative_to(flows_dir).as_posix() for p in flows_dir.rglob("*.flow")
    )


def test_file_beside_caller_for_groups_and_sub_flows(tmp_path):
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("main", file_beside_caller=True)
    with interface.group("caller"):
        interface.add_test("caller_test")
        with interface.group("sub", file_beside_caller=True):
            interface.add_test("sub_test")
            with interface.group("grandchild"):
                interface.add_test("grandchild_test")
            sub2 = om.prog_gen.start_new_flow(
                "beside_sub", sub_flow=True, file_beside_caller=True
            )
            interface.add_test("beside_sub_test")
            om.prog_gen.end_flow(sub2)
    with interface.group("empty", file_beside_caller=True):
        pass
    om.prog_gen.end_flow(refs)

    files = om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))
    rel_returned = sorted(
        Path(f).relative_to(tmp_path / "flows").as_posix()
        for f in files
        if str(f).endswith(".flow")
    )
    expected = [
        "EMPTY.flow",
        "MAIN.flow",
        "main/BESIDE_SUB.flow",
        "main/CALLER.flow",
        "main/SUB.flow",
        "main/caller/sub/GRANDCHILD.flow",
    ]
    assert rel_returned == expected
    assert _rel_flow_files(tmp_path) == expected

    top = (tmp_path / "flows" / "MAIN.flow").read_text()
    assert "flow CALLER calls flows.main.CALLER { }" in top
    assert "flow EMPTY calls flows.EMPTY { }" in top

    caller = (tmp_path / "flows" / "main" / "CALLER.flow").read_text()
    assert "flow SUB calls flows.main.SUB { }" in caller
    assert "SUB.execute();" in caller

    sub = (tmp_path / "flows" / "main" / "SUB.flow").read_text()
    assert "flow GRANDCHILD calls flows.main.caller.sub.GRANDCHILD { }" in sub
    assert "flow BESIDE_SUB calls flows.main.BESIDE_SUB { }" in sub


def test_file_name_keeps_instance_name_distinct_and_supports_beside_caller_and_repeat(
    tmp_path,
):
    om.prog_gen.set_smt8_options(False, False, keep_sub_flow_instance_case=True)
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("main")

    with interface.group("thermal_diode_post", file_name="THERMAL_TDIODE_POST_CAL"):
        interface.add_test("diode_test")
        with interface.group("inner"):
            interface.add_test("inner_test")
        with interface.group(
            "beside", file_beside_caller=True, file_name="BESIDE_FILE"
        ):
            interface.add_test("beside_test")

    # Repeat the renamed group by its logical name
    prog_gen.repeat_sub_flow("thermal_diode_post")

    # Sub-flow via start_new_flow with file_name
    sf = om.prog_gen.start_new_flow(
        "direct_sub", sub_flow=True, file_name="DIRECT_SUB_FILE"
    )
    interface.add_test("direct_test")
    om.prog_gen.end_flow(sf)

    # Beside caller under a file name while a sibling uses the instance name
    with interface.group("child"):
        interface.add_test("child_test")
    with interface.group("parent"):
        with interface.group(
            "child", file_name="RENAMED_CHILD", file_beside_caller=True
        ):
            interface.add_test("renamed_child_test")

    # Beside caller taking the caller's original logical name after caller is renamed
    with interface.group("parent2", file_name="RENAMED_PARENT"):
        with interface.group(
            "child2", file_name="PARENT2", file_beside_caller=True
        ):
            interface.add_test("child2_test")

    om.prog_gen.end_flow(refs)
    om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))

    assert _rel_flow_files(tmp_path) == [
        "MAIN.flow",
        "main/BESIDE_FILE.flow",
        "main/CHILD.flow",
        "main/DIRECT_SUB_FILE.flow",
        "main/PARENT.flow",
        "main/PARENT2.flow",
        "main/RENAMED_CHILD.flow",
        "main/RENAMED_PARENT.flow",
        "main/THERMAL_TDIODE_POST_CAL.flow",
        "main/thermal_diode_post/INNER.flow",
    ]

    main = (tmp_path / "flows" / "MAIN.flow").read_text()
    assert (
        "flow thermal_diode_post calls flows.main.THERMAL_TDIODE_POST_CAL { }"
        in main
    )
    assert main.count("thermal_diode_post.execute();") == 2
    assert "flow direct_sub calls flows.main.DIRECT_SUB_FILE { }" in main
    assert "flow parent2 calls flows.main.RENAMED_PARENT { }" in main

    renamed = (
        tmp_path / "flows" / "main" / "THERMAL_TDIODE_POST_CAL.flow"
    ).read_text()
    assert renamed.startswith("flow THERMAL_TDIODE_POST_CAL {")
    assert "flow inner calls flows.main.thermal_diode_post.INNER { }" in renamed
    assert "flow beside calls flows.main.BESIDE_FILE { }" in renamed

    parent = (tmp_path / "flows" / "main" / "PARENT.flow").read_text()
    assert "flow child calls flows.main.RENAMED_CHILD { }" in parent
    assert (tmp_path / "flows" / "main" / "RENAMED_CHILD.flow").read_text().startswith(
        "flow RENAMED_CHILD {"
    )

    renamed_parent = (
        tmp_path / "flows" / "main" / "RENAMED_PARENT.flow"
    ).read_text()
    assert renamed_parent.startswith("flow RENAMED_PARENT {")
    assert "flow child2 calls flows.main.PARENT2 { }" in renamed_parent
    assert (tmp_path / "flows" / "main" / "PARENT2.flow").read_text().startswith(
        "flow PARENT2 {"
    )


def test_top_level_file_name_override(tmp_path):
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("main", file_name="CUSTOM_TOP")
    with interface.group("child"):
        interface.add_test("t1")
    om.prog_gen.end_flow(refs)

    om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))
    assert _rel_flow_files(tmp_path) == [
        "CUSTOM_TOP.flow",
        "main/CHILD.flow",
    ]
    top = (tmp_path / "flows" / "CUSTOM_TOP.flow").read_text()
    assert top.startswith("flow CUSTOM_TOP {")
    assert "flow CHILD calls flows.main.CHILD { }" in top


@pytest.mark.parametrize("o1_formatting", [False, True])
def test_omit_if_empty_behaviour(tmp_path, o1_formatting):
    om.prog_gen.set_smt8_options(False, False, o1_formatting=o1_formatting)
    interface = om.interface.PyInterface()

    # 1. Completely empty with omit_if_empty=True -> omitted
    r1 = om.prog_gen.start_new_flow("empty_omitted", omit_if_empty=True)
    om.prog_gen.end_flow(r1)

    # 2. Only input variable declaration -> omitted
    r2 = om.prog_gen.start_new_flow("input_only", omit_if_empty=True)
    interface.declare_input_variable("in_var")
    om.prog_gen.end_flow(r2)

    # 3. Only another tester's content -> omitted for SMT8
    r3 = om.prog_gen.start_new_flow("other_tester_only", omit_if_empty=True)
    eq_ref, _ = om.prog_gen.start_eq_block(["V93KSMT7"])
    interface.log("smt7 only")
    om.prog_gen.end_eq_block(eq_ref)
    om.prog_gen.end_flow(r3)

    # 4. Empty with default omit_if_empty=False -> written
    r4 = om.prog_gen.start_new_flow("empty_kept")
    om.prog_gen.end_flow(r4)

    # 5. Non-empty execute (log) -> written
    r5 = om.prog_gen.start_new_flow("with_log", omit_if_empty=True)
    interface.log("hello")
    om.prog_gen.end_flow(r5)

    # 6. Non-empty output variable declaration -> written
    r6 = om.prog_gen.start_new_flow("with_output_var", omit_if_empty=True)
    interface.declare_output_variable("out_var")
    om.prog_gen.end_flow(r6)

    # 7. Non-empty setup via resources(keep_flows=True) sub-flow -> written
    r7 = om.prog_gen.start_new_flow("with_kept_subflow", omit_if_empty=True)
    with interface.resources(keep_flows=True):
        sf = om.prog_gen.start_new_flow("kept_empty_sub", sub_flow=True, omit_if_empty=True)
        om.prog_gen.end_flow(sf)
    om.prog_gen.end_flow(r7)

    # 8. Empty sub-flow placed beside caller -> neither top nor sub-flow omitted
    r8 = om.prog_gen.start_new_flow("with_beside_empty", omit_if_empty=True)
    with interface.group("empty_beside", file_beside_caller=True):
        pass
    om.prog_gen.end_flow(r8)

    # 9. External flow call in setup -> written
    r9 = om.prog_gen.start_new_flow("with_external", omit_if_empty=True)
    prog_gen.call_external_flow("common.flows.EXT")
    om.prog_gen.end_flow(r9)

    files = om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))
    rel_returned = sorted(
        Path(f).relative_to(tmp_path / "flows").as_posix()
        for f in files
        if str(f).endswith(".flow")
    )
    expected = [
        "EMPTY_BESIDE.flow",
        "EMPTY_KEPT.flow",
        "WITH_BESIDE_EMPTY.flow",
        "WITH_EXTERNAL.flow",
        "WITH_KEPT_SUBFLOW.flow",
        "WITH_LOG.flow",
        "WITH_OUTPUT_VAR.flow",
        "with_kept_subflow/KEPT_EMPTY_SUB.flow",
    ]
    assert rel_returned == expected
    assert _rel_flow_files(tmp_path) == expected


def test_omit_if_empty_writes_no_files_or_flows_dir_when_all_omitted(tmp_path):
    r = om.prog_gen.start_new_flow("only_empty", omit_if_empty=True)
    om.prog_gen.end_flow(r)

    files = om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))
    assert files == []
    assert not (tmp_path / "flows").exists()


def test_omit_if_empty_with_create_limits_file_all_omitted(tmp_path):
    om.prog_gen.set_smt8_options(True, False)
    r = om.prog_gen.start_new_flow("only_empty", omit_if_empty=True)
    om.prog_gen.end_flow(r)

    files = om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))
    assert files == []
    assert not (tmp_path / "flows").exists()
    assert not (tmp_path / "limits").exists()
    assert list(tmp_path.rglob("*")) == []


def test_omit_if_empty_with_create_limits_file_mixed_flows(tmp_path):
    om.prog_gen.set_smt8_options(True, False)
    interface = om.interface.PyInterface()

    r1 = om.prog_gen.start_new_flow("empty_omitted", omit_if_empty=True)
    om.prog_gen.end_flow(r1)

    r2 = om.prog_gen.start_new_flow("other_tester_only", omit_if_empty=True)
    eq_ref, _ = om.prog_gen.start_eq_block(["V93KSMT7"])
    interface.log("smt7 only")
    om.prog_gen.end_eq_block(eq_ref)
    om.prog_gen.end_flow(r2)

    r3 = om.prog_gen.start_new_flow("active_flow", omit_if_empty=True)
    interface.add_test("t1")
    om.prog_gen.end_flow(r3)

    r4 = om.prog_gen.start_new_flow("empty_kept")
    om.prog_gen.end_flow(r4)

    files = om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))
    rel_returned = sorted(Path(f).relative_to(tmp_path).as_posix() for f in files)
    rel_on_disk = sorted(
        p.relative_to(tmp_path).as_posix()
        for p in tmp_path.rglob("*")
        if p.is_file()
    )
    expected = [
        "flows/ACTIVE_FLOW.flow",
        "flows/EMPTY_KEPT.flow",
        "limits/Main.ACTIVE_FLOW_Tests.csv",
        "limits/Main.EMPTY_KEPT_Tests.csv",
    ]
    assert rel_returned == expected
    assert rel_on_disk == expected

    active_limits = (tmp_path / "limits" / "Main.ACTIVE_FLOW_Tests.csv").read_text()
    assert "t1,t1" in active_limits
    assert not (tmp_path / "limits" / "Main.EMPTY_OMITTED_Tests.csv").exists()
    assert not (tmp_path / "limits" / "Main.OTHER_TESTER_ONLY_Tests.csv").exists()


def test_omit_if_empty_skips_visualization_for_omitted_flows(tmp_path):
    om.prog_gen.set_smt8_options(True, False)
    prog_gen.set_flow_visualization(True)
    try:
        # All flows omitted -> no flow, limits, or visualization files
        all_omitted_dir = tmp_path / "all_omitted"
        r = om.prog_gen.start_new_flow("empty_viz", omit_if_empty=True)
        om.prog_gen.end_flow(r)
        files = om.prog_gen.render_program_for("V93KSMT8", str(all_omitted_dir))
        assert files == []
        assert not all_omitted_dir.exists()

        # Mixed omitted + non-empty -> visualization emitted only for non-empty flow
        om.prog_gen.reset()
        om.prog_gen.set_smt8_options(True, False)
        mixed_dir = tmp_path / "mixed"
        interface = om.interface.PyInterface()
        r1 = om.prog_gen.start_new_flow("omitted_flow", omit_if_empty=True)
        om.prog_gen.end_flow(r1)
        r2 = om.prog_gen.start_new_flow("rendered_flow", omit_if_empty=True)
        interface.log("active")
        om.prog_gen.end_flow(r2)
        files = om.prog_gen.render_program_for("V93KSMT8", str(mixed_dir))
        rel_returned = sorted(Path(f).relative_to(mixed_dir).as_posix() for f in files)
        rel_on_disk = sorted(
            p.relative_to(mixed_dir).as_posix()
            for p in mixed_dir.rglob("*")
            if p.is_file()
        )
        expected = [
            "flow_visualizations/rendered_flow.flow.html",
            "flow_visualizations/rendered_flow.flow.json",
            "flows/RENDERED_FLOW.flow",
            "limits/Main.RENDERED_FLOW_Tests.csv",
        ]
        assert rel_returned == expected
        assert rel_on_disk == expected
    finally:
        prog_gen.set_flow_visualization(False)


@pytest.mark.parametrize("flow_path_arg", ["pkg.sub.flows", "pkg/sub/flows"])
@pytest.mark.parametrize("prefix_arg", ["mod_a.ws1", "mod_a.ws1."])
def test_flow_path_and_calls_package_prefix_and_interactions(
    tmp_path, flow_path_arg, prefix_arg
):
    om.prog_gen.set_smt8_options(
        True,
        False,
        flow_path=flow_path_arg,
        calls_package_prefix=prefix_arg,
    )
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("main")
    om.prog_gen.set_namespace("ns_inner")
    with interface.group("caller"):
        interface.add_test("t1")
        with interface.group(
            "sub", file_beside_caller=True, file_name="CUSTOM_SUB"
        ):
            interface.add_test("t2")
    prog_gen.call_external_flow("ext.pkg.POWERDOWN")
    om.prog_gen.end_flow(refs)

    files = om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))
    # Default flows/ directory must NOT be created
    assert not (tmp_path / "flows").exists()
    # Limits file still goes under <output_dir>/limits/
    assert (tmp_path / "limits" / "Main.MAIN_Tests.csv").is_file()

    pkg_root = tmp_path / "pkg" / "sub" / "flows"
    assert _rel_flow_files(tmp_path, "pkg/sub/flows") == [
        "MAIN.flow",
        "main/CALLER.flow",
        "main/CUSTOM_SUB.flow",
    ]
    flow_files = sorted(
        Path(f).relative_to(pkg_root).as_posix()
        for f in files
        if str(f).endswith(".flow")
    )
    assert flow_files == ["MAIN.flow", "main/CALLER.flow", "main/CUSTOM_SUB.flow"]

    main = (pkg_root / "MAIN.flow").read_text()
    assert (
        "flow CALLER calls mod_a.ws1.ns_inner.pkg.sub.flows.main.CALLER { }"
        in main
    )
    # External flow calls keep their exact qualified path without prefixing
    assert "flow POWERDOWN calls ext.pkg.POWERDOWN { }" in main

    caller = (pkg_root / "main" / "CALLER.flow").read_text()
    assert (
        "flow SUB calls mod_a.ws1.ns_inner.pkg.sub.flows.main.CUSTOM_SUB { }"
        in caller
    )


def test_filename_collisions_raise_errors(tmp_path):
    # 1. Beside-caller colliding with sibling
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("main")
    with interface.group("child"):
        interface.add_test("t1")
    with interface.group("parent"):
        with interface.group("child", file_beside_caller=True):
            interface.add_test("t2")
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="already writes that path"):
        om.prog_gen.render_program_for("V93KSMT8", str(tmp_path / "c1"))

    # 2. Beside-caller colliding with its own caller
    om.prog_gen.reset()
    refs = om.prog_gen.start_new_flow("main")
    with interface.group("parent"):
        with interface.group("parent", file_beside_caller=True):
            interface.add_test("t1")
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="already writes that path"):
        om.prog_gen.render_program_for("V93KSMT8", str(tmp_path / "c2"))

    # 3. Two groups with the same custom file_name in the same directory
    om.prog_gen.reset()
    refs = om.prog_gen.start_new_flow("main")
    with interface.group("a", file_name="SHARED"):
        interface.add_test("t1")
    with interface.group("b", file_name="SHARED"):
        interface.add_test("t2")
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="already writes that path"):
        om.prog_gen.render_program_for("V93KSMT8", str(tmp_path / "c3"))

    # 4. Two top-level flows with the same file_name
    om.prog_gen.reset()
    r1 = om.prog_gen.start_new_flow("f1", file_name="DUP")
    interface.log("one")
    om.prog_gen.end_flow(r1)
    r2 = om.prog_gen.start_new_flow("f2", file_name="DUP")
    interface.log("two")
    om.prog_gen.end_flow(r2)
    with pytest.raises(RuntimeError, match="already writes that path"):
        om.prog_gen.render_program_for("V93KSMT8", str(tmp_path / "c4"))

    # 5. Omitted empty top-level flow does not collide with a later top-level flow
    om.prog_gen.reset()
    r1 = om.prog_gen.start_new_flow("f1", file_name="REUSED", omit_if_empty=True)
    om.prog_gen.end_flow(r1)
    r2 = om.prog_gen.start_new_flow("f2", file_name="REUSED")
    interface.log("two")
    om.prog_gen.end_flow(r2)
    out5 = tmp_path / "c5"
    om.prog_gen.render_program_for("V93KSMT8", str(out5))
    assert _rel_flow_files(out5) == ["REUSED.flow"]

    # 6. Populated top-level flow followed by an omitted empty top-level flow does not collide
    om.prog_gen.reset()
    r1 = om.prog_gen.start_new_flow("f1", file_name="REUSED", omit_if_empty=True)
    interface.log("one")
    om.prog_gen.end_flow(r1)
    r2 = om.prog_gen.start_new_flow("f2", file_name="REUSED", omit_if_empty=True)
    om.prog_gen.end_flow(r2)
    out6 = tmp_path / "c6"
    om.prog_gen.render_program_for("V93KSMT8", str(out6))
    assert _rel_flow_files(out6) == ["REUSED.flow"]
    assert 'println("one");' in (out6 / "flows" / "REUSED.flow").read_text()


@pytest.mark.parametrize(
    "bad_name",
    ["", "1ST", "a.b", "a/b", "a\\b", "../escape", "foo.flow", "a b"],
)
def test_invalid_file_name_rejected_before_opening_flow_or_conditions(bad_name):
    interface = om.interface.PyInterface()
    with pytest.raises(ValueError, match="Flow file_name"):
        om.prog_gen.start_new_flow("top", file_name=bad_name)

    refs = om.prog_gen.start_new_flow("top")
    with pytest.raises(ValueError, match="Flow file_name"):
        om.prog_gen.start_new_flow("sub", sub_flow=True, file_name=bad_name)
    with pytest.raises(ValueError, match="Flow file_name"):
        interface.group("grp", if_flag="f", file_name=bad_name)
    om.prog_gen.end_flow(refs)
    # No stray condition or group left open
    assert "IfFlag" not in om.prog_gen.ast_str()
    assert "Group" not in om.prog_gen.ast_str()


def test_repeat_group_rejects_file_placement_options():
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("top")
    with pytest.raises(ValueError, match="file_beside_caller"):
        interface.group("g", repeat=True, file_beside_caller=True)
    with pytest.raises(ValueError, match="file_name"):
        interface.group("g", repeat=True, file_name="CUSTOM")
    with pytest.raises(TypeError, match="expected a String or None"):
        interface.group("g", file_name=123)
    with pytest.raises(TypeError, match="expected a Boolean"):
        interface.group("g", file_beside_caller="yes")
    om.prog_gen.end_flow(refs)


@pytest.mark.parametrize(
    "bad_path",
    [
        "",
        "/pkg/flows",
        "\\pkg\\flows",
        "../flows",
        "./flows",
        "pkg/../flows",
        "pkg.sub/flows",
        "pkg..flows",
        ".pkg.flows",
        "pkg.flows.",
        "pkg/flows/",
        "pkg//flows",
        "pkg/1bad",
        "pkg/a b",
    ],
)
def test_invalid_flow_path_rejected_atomically(tmp_path, bad_path):
    om.prog_gen.set_smt8_options(
        False, False, flow_path="valid.flows", calls_package_prefix="valid_mod"
    )
    with pytest.raises(ValueError, match="SMT8 flow_path"):
        om.prog_gen.set_smt8_options(
            False, False, flow_path=bad_path, calls_package_prefix="other_mod"
        )
    # Previous valid config must remain intact
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("main")
    with interface.group("sub"):
        interface.add_test("t1")
    om.prog_gen.end_flow(refs)
    om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))
    main = (tmp_path / "valid" / "flows" / "MAIN.flow").read_text()
    assert "flow SUB calls valid_mod.valid.flows.main.SUB { }" in main


@pytest.mark.parametrize(
    "bad_prefix",
    [
        "",
        ".",
        "..",
        ".pkg",
        "pkg..sub",
        "pkg.sub..",
        "pkg/sub",
        "../pkg",
        "1bad.pkg",
        "pkg sub",
    ],
)
def test_invalid_calls_package_prefix_rejected_atomically(tmp_path, bad_prefix):
    om.prog_gen.set_smt8_options(
        False, False, flow_path="valid.flows", calls_package_prefix="valid_mod"
    )
    with pytest.raises(ValueError, match="SMT8 calls_package_prefix"):
        om.prog_gen.set_smt8_options(
            False, False, flow_path="other.flows", calls_package_prefix=bad_prefix
        )
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("main")
    with interface.group("sub"):
        interface.add_test("t1")
    om.prog_gen.end_flow(refs)
    om.prog_gen.render_program_for("V93KSMT8", str(tmp_path))
    main = (tmp_path / "valid" / "flows" / "MAIN.flow").read_text()
    assert "flow SUB calls valid_mod.valid.flows.main.SUB { }" in main


def test_non_smt8_testers_ignore_smt8_flow_file_options_cleanly(tmp_path):
    om.prog_gen.set_smt8_options(
        False, False, flow_path="pkg.flows", calls_package_prefix="mod_a.ws1"
    )
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("main", file_name="CUSTOM_MAIN", omit_if_empty=True)
    sf = om.prog_gen.start_new_flow(
        "sub", sub_flow=True, file_beside_caller=True, file_name="CUSTOM_SUB"
    )
    interface.log("inside sub")
    om.prog_gen.end_flow(sf)
    with interface.group("grp", file_beside_caller=True, file_name="CUSTOM_GRP"):
        interface.log("inside grp")
    om.prog_gen.end_flow(refs)

    smt7_files = om.prog_gen.render_program_for("V93KSMT7", str(tmp_path / "smt7"))
    assert smt7_files
    uflex_files = om.prog_gen.render_program_for("ULTRAFLEX", str(tmp_path / "uflex"))
    assert uflex_files


def test_serialized_ast_is_unchanged_with_flow_file_options():
    interface = om.interface.PyInterface()

    refs = om.prog_gen.start_new_flow("main")
    sf = om.prog_gen.start_new_flow("sub", sub_flow=True)
    interface.log("hi")
    om.prog_gen.end_flow(sf)
    with interface.group("grp", id="g1"):
        interface.log("grp")
    om.prog_gen.end_flow(refs)
    baseline_pickle = bytes(om.prog_gen.ast())
    baseline_str = om.prog_gen.ast_str()

    om.prog_gen.reset()
    refs = om.prog_gen.start_new_flow(
        "main", file_name="CUSTOM_MAIN", omit_if_empty=True
    )
    sf = om.prog_gen.start_new_flow(
        "sub", sub_flow=True, file_beside_caller=True, file_name="CUSTOM_SUB"
    )
    interface.log("hi")
    om.prog_gen.end_flow(sf)
    with interface.group(
        "grp", id="g1", file_beside_caller=True, file_name="CUSTOM_GRP"
    ):
        interface.log("grp")
    om.prog_gen.end_flow(refs)

    assert bytes(om.prog_gen.ast()) == baseline_pickle
    assert om.prog_gen.ast_str() == baseline_str
