"""Tests for first-class setupRef(...) attribute values on V93K SMT8."""

import json
import pickle
import pytest
import origen_metal._origen_metal as om
import origen_metal.prog_gen as prog_gen
from origen_metal.prog_gen import SetupRef, setup_ref


@pytest.fixture(autouse=True)
def reset_program_generator():
    """Reset global program-generation state around every test."""
    om.prog_gen.reset()
    om.prog_gen.set_smt8_options(True, True)
    om.prog_gen.set_test_template_load_path([])
    yield
    om.prog_gen.reset()
    om.prog_gen.set_smt8_options(True, True)
    om.prog_gen.set_test_template_load_path([])


def _write_template(root, library, name, body):
    path = root / "v93ksmt8" / library / "{}.json".format(name)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(body))


def _render_flow(tmp_path, name="MAIN"):
    files = om.prog_gen.render_program_for("v93ksmt8", str(tmp_path / "flows"))
    target = "{}.flow".format(name)
    flow = next(f for f in files if str(f).replace("\\", "/").endswith("/" + target) or str(f).endswith(target))
    with open(flow, "r") as fh:
        return fh.read()


def test_setup_ref_value_semantics_and_validation():
    ref = SetupRef("my_pkg.sub.specs.MainSpec")
    assert ref.reference == "my_pkg.sub.specs.MainSpec"
    assert str(ref) == "setupRef(my_pkg.sub.specs.MainSpec)"
    assert repr(ref) == 'SetupRef("my_pkg.sub.specs.MainSpec")'
    assert ref == setup_ref("my_pkg.sub.specs.MainSpec")
    assert ref == om.prog_gen.SetupRef("my_pkg.sub.specs.MainSpec")
    assert ref == prog_gen.setup_ref("my_pkg.sub.specs.MainSpec")
    assert ref != SetupRef("my_pkg.sub.specs.OtherSpec")
    assert ref != "my_pkg.sub.specs.MainSpec"
    assert not (ref == "my_pkg.sub.specs.MainSpec")
    assert hash(ref) == hash(SetupRef("my_pkg.sub.specs.MainSpec"))
    assert {ref: 1}[setup_ref("my_pkg.sub.specs.MainSpec")] == 1
    assert SetupRef("SingleIdent").reference == "SingleIdent"

    with pytest.raises(TypeError):
        _ = ref < SetupRef("z.y")

    for bad in [
        "",
        " ",
        ".leading",
        "trailing.",
        "double..dot",
        "1bad.ref",
        "pkg.bad ref",
        "pkg.ref;drop",
        "setupRef(pkg.specs.Main)",
    ]:
        with pytest.raises(ValueError, match="Invalid setupRef target"):
            SetupRef(bad)


def test_suite_and_method_arbitrary_and_nested_setup_refs(tmp_path):
    tpl_dir = tmp_path / "templates"
    _write_template(
        tpl_dir,
        "custom_lib",
        "functional",
        {
            "class_name": "example.tm.Functional",
            "parameters": {
                "label": {"type": "String"},
                "declaredSpec": {"type": "String", "value": "default_spec"},
                "typedRef": {"type": "SetupRef"},
                "refList": {"type": "ListStrings"},
            },
            "collections": {
                "entries": {
                    "parameters": {
                        "spec": {"type": "String"},
                    }
                }
            },
        },
    )
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    om.prog_gen.set_smt8_options(False, False)

    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(8)
    refs = om.prog_gen.start_new_flow("main", None, None, None)
    om.prog_gen.set_namespace("program_ns")

    tm = v93k.new_test_method("functional", "custom_lib")
    ts = v93k.new_test_suite("custom_suite")
    # Suite-level SetupRefs work even before test_method is attached
    ts.set_attr("operatingSequence", SetupRef("pkg_a.opSeqs.burst_1"))
    ts.set_attr("specification", setup_ref("pkg_b.sub.mainSpec.Spc_1"))
    ts.set_attr("measurement.customRef", SetupRef("pkg_c.refs.CustomTarget"))
    ts.set_attr("deep.nested.attr", SetupRef("pkg_d.lvl1.lvl2.Item"))
    ts.test_method = tm

    # Method-level SetupRefs on declared, typed, nested/undeclared, and list attributes
    tm.set_attr("label", "setupRef(stays_quoted)")
    tm.set_attr("declaredSpec", SetupRef("pkg_e.specs.Declared"))
    tm.set_attr("typedRef", "pkg_f.specs.CoercedFromString")
    tm.set_attr("method.nested.ref", SetupRef("pkg_g.specs.MethodNested"))
    tm.set_attr("refList", [SetupRef("pkg_h.specs.One"), "plain"])

    # Collection-item SetupRefs on both declared and custom dotted attributes
    item = tm.add_collection_item("entries", "0")
    item.set_attr("spec", SetupRef("pkg_i.specs.ItemSpec"))
    item.set_attr("custom.itemRef", SetupRef("pkg_j.specs.ItemNested"))

    interface.add_test(ts, False)
    om.prog_gen.end_flow(refs)

    rendered = _render_flow(tmp_path)
    expected_suite = (
        "        suite custom_suite calls example.tm.Functional {\n"
        "            operatingSequence = setupRef(pkg_a.opSeqs.burst_1);\n"
        "            specification = setupRef(pkg_b.sub.mainSpec.Spc_1);\n"
        "            measurement.customRef = setupRef(pkg_c.refs.CustomTarget);\n"
        "            deep.nested.attr = setupRef(pkg_d.lvl1.lvl2.Item);\n"
        "            declaredSpec = setupRef(pkg_e.specs.Declared);\n"
        "            entries[0] = {\n"
        "                custom.itemRef = setupRef(pkg_j.specs.ItemNested);\n"
        "                spec = setupRef(pkg_i.specs.ItemSpec);\n"
        "            };\n"
        "            label = \"setupRef(stays_quoted)\";\n"
        "            method.nested.ref = setupRef(pkg_g.specs.MethodNested);\n"
        "            refList = #[setupRef(pkg_h.specs.One), \"plain\"];\n"
        "            typedRef = setupRef(pkg_f.specs.CoercedFromString);\n"
        "        }\n"
    )
    assert expected_suite in rendered, rendered


def test_legacy_pattern_and_spec_unchanged_and_direct_override(tmp_path):
    tpl_dir = tmp_path / "templates"
    _write_template(
        tpl_dir,
        "custom_lib",
        "simple",
        {
            "class_name": "example.tm.Simple",
            "parameters": {
                "pinList": {"type": "String"},
            },
        },
    )
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    om.prog_gen.set_smt8_options(False, False)

    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(8)
    refs = om.prog_gen.start_new_flow("main", None, None, None)
    om.prog_gen.set_namespace("my_ns")

    # Legacy string pattern/spec keep measurement.pattern/measurement.specification + namespace prefix
    tm_legacy = v93k.new_test_method("simple", "custom_lib")
    tm_legacy.set_attr("pinList", "VDD,VSS")
    ts_legacy = v93k.new_test_suite("legacy_suite")
    ts_legacy.pattern = "pat_1"
    ts_legacy.spec = "spec_1"
    ts_legacy.test_method = tm_legacy
    interface.add_test(ts_legacy, False)

    # Direct SetupRef on pattern/spec renders exact attribute names without prefixes
    tm_direct = v93k.new_test_method("simple", "custom_lib")
    ts_direct = v93k.new_test_suite("direct_suite")
    ts_direct.pattern = SetupRef("other_pkg.patterns.pat_2")
    ts_direct.spec = SetupRef("other_pkg.specs.spec_2")
    ts_direct.test_method = tm_direct
    interface.add_test(ts_direct, False)

    # Explicit measurement.pattern / measurement.specification as SetupRef via set_attr and kwargs
    tm_meas = v93k.new_test_method("simple", "custom_lib")
    ts_meas = v93k.new_test_suite(
        "meas_suite",
        operatingSequence=SetupRef("seq_pkg.opSeqs.burst_2"),
    )
    ts_meas.set_attr("measurement.pattern", SetupRef("pat_pkg.patterns.pat_3"))
    ts_meas.set_attr("measurement.specification", SetupRef("spec_pkg.mainSpec.spec_3"))
    ts_meas.test_method = tm_meas
    interface.add_test(ts_meas, False)

    om.prog_gen.end_flow(refs)
    rendered = _render_flow(tmp_path)

    assert (
        "        suite legacy_suite calls example.tm.Simple {\n"
        "            measurement.pattern = setupRef(my_ns.patterns.pat_1);\n"
        "            measurement.specification = setupRef(my_ns.specs.spec_1);\n"
        "            pinList = \"VDD,VSS\";\n"
        "        }\n"
    ) in rendered, rendered

    assert (
        "        suite direct_suite calls example.tm.Simple {\n"
        "            pattern = setupRef(other_pkg.patterns.pat_2);\n"
        "            spec = setupRef(other_pkg.specs.spec_2);\n"
        "        }\n"
    ) in rendered, rendered

    assert (
        "        suite meas_suite calls example.tm.Simple {\n"
        "            operatingSequence = setupRef(seq_pkg.opSeqs.burst_2);\n"
        "            measurement.pattern = setupRef(pat_pkg.patterns.pat_3);\n"
        "            measurement.specification = setupRef(spec_pkg.mainSpec.spec_3);\n"
        "        }\n"
    ) in rendered, rendered


def test_overwrite_clear_and_o1_formatting(tmp_path):
    tpl_dir = tmp_path / "templates"
    _write_template(
        tpl_dir,
        "custom_lib",
        "simple",
        {
            "class_name": "example.tm.Simple",
            "parameters": {
                "specification": {"type": "String", "value": "default_spec"},
                "zParam": {"type": "String"},
                "AParam": {"type": "String"},
            },
        },
    )
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    om.prog_gen.set_smt8_options(False, False, o1_formatting=True)

    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(8)
    refs = om.prog_gen.start_new_flow("main", None, None, None)

    tm = v93k.new_test_method("simple", "custom_lib")
    tm.set_attr("zParam", "z")
    tm.set_attr("AParam", "a")
    tm.set_attr("removedMethodRef", SetupRef("pkg.specs.Gone"))
    tm.set_attr("removedMethodRef", None)

    ts = v93k.new_test_suite("o1_suite")
    ts.set_attr("operatingSequence", SetupRef("pkg.opSeqs.first"))
    ts.set_attr("operatingSequence", SetupRef("pkg.opSeqs.second"))
    ts.set_attr("removedSuiteRef", SetupRef("pkg.specs.AlsoGone"))
    ts.set_attr("removedSuiteRef", None)
    # Suite SetupRef overrides matching method parameter without duplicating it
    ts.set_attr("specification", SetupRef("pkg.specs.SuiteWins"))
    ts.test_method = tm
    interface.add_test(ts, False)

    om.prog_gen.end_flow(refs)
    rendered = _render_flow(tmp_path)

    assert (
        "        suite o1_suite calls example.tm.Simple {\n"
        "            operatingSequence = setupRef(pkg.opSeqs.second);\n"
        "            specification = setupRef(pkg.specs.SuiteWins);\n"
        "            AParam = \"a\";\n"
        "            zParam = \"z\";\n"
        "        }\n"
    ) in rendered, rendered
    assert "Gone" not in rendered


def test_setup_ref_rejects_incompatible_types_and_bad_attr_names(tmp_path):
    tpl_dir = tmp_path / "templates"
    _write_template(
        tpl_dir,
        "custom_lib",
        "typed",
        {
            "class_name": "example.tm.Typed",
            "parameters": {
                "retries": {"type": "Int"},
            },
        },
    )
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    om.prog_gen.set_smt8_options(False, False)

    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(8)

    # Type mismatch on Int method parameter
    refs = om.prog_gen.start_new_flow("bad_int", None, None, None)
    tm = v93k.new_test_method("typed", "custom_lib")
    tm.set_attr("retries", SetupRef("pkg.specs.Wrong"))
    ts = v93k.new_test_suite("s1")
    ts.test_method = tm
    interface.add_test(ts, False)
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="does not match the required type"):
        om.prog_gen.render_program_for("v93ksmt8", str(tmp_path / "out_int"))

    # Invalid dotted attribute name
    om.prog_gen.reset()
    refs = om.prog_gen.start_new_flow("bad_attr", None, None, None)
    tm = v93k.new_test_method("typed", "custom_lib")
    ts = v93k.new_test_suite("s2")
    ts.set_attr("bad attr name", SetupRef("pkg.specs.Ok"))
    ts.test_method = tm
    interface.add_test(ts, False)
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="Invalid setupRef attribute name"):
        om.prog_gen.render_program_for("v93ksmt8", str(tmp_path / "out_attr"))

    # Assigning SetupRef to suite name is rejected
    om.prog_gen.reset()
    refs = om.prog_gen.start_new_flow("bad_name", None, None, None)
    tm = v93k.new_test_method("typed", "custom_lib")
    ts = v93k.new_test_suite("s3")
    ts.set_attr("name", SetupRef("pkg.specs.Ok"))
    ts.test_method = tm
    interface.add_test(ts, False)
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="Cannot assign a setupRef value"):
        om.prog_gen.render_program_for("v93ksmt8", str(tmp_path / "out_name"))


def test_measurement_collision_emits_once_and_aligns_pattern_bookkeeping(tmp_path):
    tpl_dir = tmp_path / "templates"
    _write_template(
        tpl_dir,
        "custom_lib",
        "simple",
        {
            "class_name": "example.tm.Simple",
            "parameters": {
                "pinList": {"type": "String"},
            },
        },
    )
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    om.prog_gen.set_smt8_options(False, False)

    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(8)
    refs = om.prog_gen.start_new_flow("main", None, None, None)

    # Suite legacy pattern/spec overridden by method SetupRef on measurement.pattern/specification
    tm_method_wins = v93k.new_test_method("simple", "custom_lib")
    tm_method_wins.set_attr("measurement.pattern", SetupRef("pkg.patterns.Qualified"))
    tm_method_wins.set_attr("measurement.specification", SetupRef("pkg.specs.QualifiedSpec"))
    ts_method_wins = v93k.new_test_suite("method_override_suite")
    ts_method_wins.pattern = "LegacyPat"
    ts_method_wins.spec = "LegacySpec"
    ts_method_wins.test_method = tm_method_wins
    interface.add_test(ts_method_wins, False)

    # Suite SetupRef overrides both legacy pattern and method SetupRef
    tm_suite_wins = v93k.new_test_method("simple", "custom_lib")
    tm_suite_wins.set_attr("measurement.pattern", SetupRef("pkg.patterns.MethodLoses"))
    ts_suite_wins = v93k.new_test_suite("suite_override_suite")
    ts_suite_wins.pattern = "LegacyPat2"
    ts_suite_wins.set_attr("measurement.pattern", SetupRef("pkg.patterns.SuiteWins"))
    ts_suite_wins.test_method = tm_suite_wins
    interface.add_test(ts_suite_wins, False)

    om.prog_gen.end_flow(refs)
    rendered = _render_flow(tmp_path)

    assert (
        "        suite method_override_suite calls example.tm.Simple {\n"
        "            measurement.pattern = setupRef(pkg.patterns.Qualified);\n"
        "            measurement.specification = setupRef(pkg.specs.QualifiedSpec);\n"
        "        }\n"
    ) in rendered, rendered
    assert (
        "        suite suite_override_suite calls example.tm.Simple {\n"
        "            measurement.pattern = setupRef(pkg.patterns.SuiteWins);\n"
        "        }\n"
    ) in rendered, rendered
    assert "LegacyPat" not in rendered
    assert "LegacySpec" not in rendered
    assert "MethodLoses" not in rendered


def test_setup_ref_rejected_on_unsupported_targets_and_allowed_for_generic_v93k_on_smt8(tmp_path):
    tpl_dir = tmp_path / "templates"
    _write_template(
        tpl_dir,
        "custom_lib",
        "simple",
        {
            "class_name": "example.tm.Simple",
            "parameters": {
                "refList": {"type": "ListStrings"},
            },
        },
    )
    # Also write an SMT7 template with a SetupRef-typed default parameter
    smt7_tpl = tpl_dir / "v93ksmt7" / "custom_lib" / "with_ref.json"
    smt7_tpl.parent.mkdir(parents=True, exist_ok=True)
    smt7_tpl.write_text(
        json.dumps(
            {
                "class_name": "example.tm.WithRef",
                "parameters": {
                    "primarySpec": {"type": "SetupRef", "value": "pkg.specs.Default"},
                    "refList": {"type": "ListStrings"},
                },
            }
        )
    )
    smt7_plain = tpl_dir / "v93ksmt7" / "custom_lib" / "simple.json"
    smt7_plain.write_text(
        json.dumps(
            {
                "class_name": "example.tm.Simple",
                "parameters": {
                    "refList": {"type": "ListStrings"},
                },
            }
        )
    )
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    om.prog_gen.set_smt8_options(False, False)

    interface = om.interface.PyInterface()

    # 1. SMT7 suite with SetupRef is rejected
    v93k7 = om.tester_apis.V93K(7)
    refs = om.prog_gen.start_new_flow("smt7_suite_ref", None, None, None)
    tm7 = v93k7.new_test_method("simple", "custom_lib")
    ts7 = v93k7.new_test_suite("s7")
    ts7.set_attr("pattern", SetupRef("pkg.patterns.Qualified"))
    ts7.test_method = tm7
    interface.add_test(ts7, False)
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="only supported when rendering for V93KSMT8"):
        om.prog_gen.render_program_for("v93ksmt7", str(tmp_path / "out_smt7_suite"))

    # 2. SMT7 list containing SetupRef is rejected
    om.prog_gen.reset()
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    refs = om.prog_gen.start_new_flow("smt7_list_ref", None, None, None)
    tm7 = v93k7.new_test_method("simple", "custom_lib")
    tm7.set_attr("refList", [SetupRef("pkg.specs.A"), "plain"])
    ts7 = v93k7.new_test_suite("s7_list")
    ts7.test_method = tm7
    interface.add_test(ts7, False)
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="only supported when rendering for V93KSMT8"):
        om.prog_gen.render_program_for("v93ksmt7", str(tmp_path / "out_smt7_list"))

    # 3. SMT7 template-imported SetupRef is rejected
    om.prog_gen.reset()
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    refs = om.prog_gen.start_new_flow("smt7_tpl_ref", None, None, None)
    tm7_tpl = v93k7.new_test_method("with_ref", "custom_lib")
    ts7 = v93k7.new_test_suite("s7_tpl")
    ts7.test_method = tm7_tpl
    interface.add_test(ts7, False)
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="only supported when rendering for V93KSMT8"):
        om.prog_gen.render_program_for("v93ksmt7", str(tmp_path / "out_smt7_tpl"))

    # 4. UltraFLEX test with SetupRef is rejected
    om.prog_gen.reset()
    refs = om.prog_gen.start_new_flow("uflex_ref", None, None, None)
    igxl = om.tester_apis.IGXL("ultraflex")
    ti = igxl.new_test_instance("t1", "functional", "std")
    ti.set_attr("customRef", SetupRef("pkg.specs.Unsupported"))
    interface.add_test(ti, False)
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="only supported when rendering for V93KSMT8"):
        om.prog_gen.render_program_for("ultraflex", str(tmp_path / "out_uflex"))

    # 5. Generic V93K definition works when rendered for SMT8 and fails when rendered for SMT7
    om.prog_gen.reset()
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    om.prog_gen.set_smt8_options(False, False)
    v93k_generic = om.tester_apis.V93K()
    refs = om.prog_gen.start_new_flow("main", None, None, None)
    tm_gen = v93k_generic.new_test_method("simple", "custom_lib")
    ts_gen = v93k_generic.new_test_suite("generic_suite")
    ts_gen.set_attr("operatingSequence", SetupRef("pkg.opSeqs.generic_burst"))
    ts_gen.test_method = tm_gen
    interface.add_test(ts_gen, False)
    om.prog_gen.end_flow(refs)

    rendered_smt8 = _render_flow(tmp_path)
    assert "operatingSequence = setupRef(pkg.opSeqs.generic_burst);" in rendered_smt8
    with pytest.raises(RuntimeError, match="only supported when rendering for V93KSMT8"):
        om.prog_gen.render_program_for("v93ksmt7", str(tmp_path / "out_generic_smt7"))


def test_suite_setup_ref_override_validates_attached_method_schema(tmp_path):
    tpl_dir = tmp_path / "templates"
    _write_template(
        tpl_dir,
        "custom_lib",
        "schema",
        {
            "class_name": "example.tm.Schema",
            "parameters": {
                "tries": {"type": "Int"},
                "mode": {"type": "String", "accepted_values": ["FAST", "SLOW"]},
            },
        },
    )
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    om.prog_gen.set_smt8_options(False, False)
    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(8)

    # Suite SetupRef set AFTER attaching method fails Int type check
    refs = om.prog_gen.start_new_flow("after_attach", None, None, None)
    tm = v93k.new_test_method("schema", "custom_lib")
    ts = v93k.new_test_suite("s_after")
    ts.test_method = tm
    ts.set_attr("tries", SetupRef("pkg.Custom"))
    interface.add_test(ts, False)
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="does not match the required type"):
        om.prog_gen.render_program_for("v93ksmt8", str(tmp_path / "out_after"))

    # Suite SetupRef set BEFORE attaching method also fails Int type check
    om.prog_gen.reset()
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    refs = om.prog_gen.start_new_flow("before_attach", None, None, None)
    tm = v93k.new_test_method("schema", "custom_lib")
    ts = v93k.new_test_suite("s_before")
    ts.set_attr("tries", SetupRef("pkg.Custom"))
    ts.test_method = tm
    interface.add_test(ts, False)
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="does not match the required type"):
        om.prog_gen.render_program_for("v93ksmt8", str(tmp_path / "out_before"))

    # Suite SetupRef violating method accepted_values constraint is rejected
    om.prog_gen.reset()
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    refs = om.prog_gen.start_new_flow("bad_constraint", None, None, None)
    tm = v93k.new_test_method("schema", "custom_lib")
    ts = v93k.new_test_suite("s_constraint")
    ts.set_attr("mode", SetupRef("pkg.Custom"))
    ts.test_method = tm
    interface.add_test(ts, False)
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="not one of the permitted values"):
        om.prog_gen.render_program_for("v93ksmt8", str(tmp_path / "out_constraint"))


def test_replacing_aliased_setup_ref_with_legacy_string_and_tname_rejection(tmp_path):
    tpl_dir = tmp_path / "templates"
    _write_template(
        tpl_dir,
        "custom_lib",
        "simple",
        {
            "class_name": "example.tm.Simple",
            "parameters": {},
        },
    )
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    om.prog_gen.set_smt8_options(False, True)
    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(8)

    # Replacing aliased SetupRef ("seqlbl") with legacy string preserves alias routing to pattern
    refs = om.prog_gen.start_new_flow("main", None, None, None)
    tm = v93k.new_test_method("simple", "custom_lib")
    ts = v93k.new_test_suite("alias_suite")
    ts.set_attr("seqlbl", SetupRef("pkg.Custom"))
    ts.set_attr("seqlbl", "Replacement")
    ts.set_attr("tname", "LimitsName")
    ts.set_attr("tname", None)
    ts.test_method = tm
    interface.add_test(ts, False)
    om.prog_gen.end_flow(refs)

    rendered = _render_flow(tmp_path)
    assert "measurement.pattern = setupRef(patterns.Replacement);" in rendered, rendered
    assert "pkg.Custom" not in rendered

    # Assigning SetupRef to tname raises an error instead of silently clearing tname
    om.prog_gen.reset()
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    refs = om.prog_gen.start_new_flow("bad_tname", None, None, None)
    tm = v93k.new_test_method("simple", "custom_lib")
    ts = v93k.new_test_suite("tname_suite")
    ts.set_attr("tname", "LimitsName")
    ts.set_attr("tname", SetupRef("pkg.Custom"))
    ts.test_method = tm
    interface.add_test(ts, False)
    om.prog_gen.end_flow(refs)
    with pytest.raises(RuntimeError, match="Cannot assign a setupRef value"):
        om.prog_gen.render_program_for("v93ksmt8", str(tmp_path / "out_tname"))


def test_plain_method_measurement_strings_preserve_legacy_assignments(tmp_path):
    tpl_dir = tmp_path / "templates"
    _write_template(
        tpl_dir,
        "custom_lib",
        "plain_meas",
        {
            "class_name": "example.tm.PlainMeas",
            "parameters": {
                "measurement.pattern": {"type": "String"},
                "measurement.specification": {"type": "String"},
            },
        },
    )
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    om.prog_gen.set_smt8_options(False, False)

    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(8)
    refs = om.prog_gen.start_new_flow("main", None, None, None)

    tm = v93k.new_test_method("plain_meas", "custom_lib")
    tm.set_attr("measurement.pattern", "plain_pat")
    tm.set_attr("measurement.specification", "plain_spec")
    ts = v93k.new_test_suite("plain_meas_suite")
    ts.pattern = "LegacyPat"
    ts.spec = "LegacySpec"
    ts.test_method = tm
    interface.add_test(ts, False)
    om.prog_gen.end_flow(refs)

    rendered = _render_flow(tmp_path)
    assert (
        "        suite plain_meas_suite calls example.tm.PlainMeas {\n"
        "            measurement.pattern = setupRef(patterns.LegacyPat);\n"
        "            measurement.specification = setupRef(specs.LegacySpec);\n"
        "            measurement.pattern = \"plain_pat\";\n"
        "            measurement.specification = \"plain_spec\";\n"
        "        }\n"
    ) in rendered, rendered


def test_suite_setup_ref_alias_resolves_to_canonical_method_field(tmp_path):
    tpl_dir = tmp_path / "templates"
    _write_template(
        tpl_dir,
        "custom_lib",
        "aliased",
        {
            "class_name": "example.tm.Aliased",
            "parameters": {
                "canonical": {"type": "String"},
                "measurement.pattern": {"type": "String"},
            },
            "aliases": {
                "alias": "canonical",
                "pat_alias": "measurement.pattern",
            },
        },
    )
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    om.prog_gen.set_smt8_options(False, False)

    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(8)
    refs = om.prog_gen.start_new_flow("main", None, None, None)

    tm = v93k.new_test_method("aliased", "custom_lib")
    tm.set_attr("canonical", "Plain")
    ts = v93k.new_test_suite("alias_suite")
    ts.pattern = "LegacyPat"
    ts.set_attr("alias", SetupRef("pkg.Special"))
    ts.set_attr("pat_alias", SetupRef("pkg.patterns.AliasedPat"))
    ts.test_method = tm
    interface.add_test(ts, False)

    # Replacing an aliased SetupRef via the canonical name clears the stale alias override
    tm2 = v93k.new_test_method("aliased", "custom_lib")
    ts2 = v93k.new_test_suite("replaced_alias_suite")
    ts2.test_method = tm2
    ts2.set_attr("alias", SetupRef("pkg.Replaced"))
    ts2.set_attr("canonical", "PlainAgain")
    interface.add_test(ts2, False)

    om.prog_gen.end_flow(refs)

    rendered = _render_flow(tmp_path)
    assert (
        "        suite alias_suite calls example.tm.Aliased {\n"
        "            canonical = setupRef(pkg.Special);\n"
        "            measurement.pattern = setupRef(pkg.patterns.AliasedPat);\n"
        "        }\n"
    ) in rendered, rendered
    assert (
        "        suite replaced_alias_suite calls example.tm.Aliased {\n"
        "            canonical = \"PlainAgain\";\n"
        "        }\n"
    ) in rendered, rendered
    assert "alias =" not in rendered
    assert "pat_alias =" not in rendered
    assert '"Plain"' not in rendered
    assert "LegacyPat" not in rendered
    assert "pkg.Replaced" not in rendered


def test_suite_setup_ref_latest_assignment_wins_across_equivalent_keys_in_both_orders(tmp_path):
    tpl_dir = tmp_path / "templates"
    _write_template(
        tpl_dir,
        "custom_lib",
        "aliased_order",
        {
            "class_name": "example.tm.AliasedOrder",
            "parameters": {
                "canonical": {"type": "String"},
            },
            "aliases": {
                "alias": "canonical",
            },
        },
    )
    om.prog_gen.set_test_template_load_path([str(tpl_dir)])
    om.prog_gen.set_smt8_options(False, False)

    interface = om.interface.PyInterface()
    v93k = om.tester_apis.V93K(8)
    refs = om.prog_gen.start_new_flow("main", None, None, None)

    # Order 1: attach test method before repeated assignments
    tm_before = v93k.new_test_method("aliased_order", "custom_lib")
    ts_before = v93k.new_test_suite("attach_before_suite")
    ts_before.test_method = tm_before
    ts_before.set_attr("alias", SetupRef("pkg.First"))
    ts_before.set_attr("canonical", SetupRef("pkg.Middle"))
    ts_before.set_attr("alias", SetupRef("pkg.Last"))
    interface.add_test(ts_before, False)

    # Order 2: attach test method after repeated assignments
    tm_after = v93k.new_test_method("aliased_order", "custom_lib")
    ts_after = v93k.new_test_suite("attach_after_suite")
    ts_after.set_attr("alias", SetupRef("pkg.First"))
    ts_after.set_attr("canonical", SetupRef("pkg.Middle"))
    ts_after.set_attr("alias", SetupRef("pkg.Last"))
    ts_after.test_method = tm_after
    interface.add_test(ts_after, False)

    om.prog_gen.end_flow(refs)

    rendered = _render_flow(tmp_path)
    assert (
        "        suite attach_before_suite calls example.tm.AliasedOrder {\n"
        "            canonical = setupRef(pkg.Last);\n"
        "        }\n"
    ) in rendered, rendered
    assert (
        "        suite attach_after_suite calls example.tm.AliasedOrder {\n"
        "            canonical = setupRef(pkg.Last);\n"
        "        }\n"
    ) in rendered, rendered
    assert "pkg.First" not in rendered
    assert "pkg.Middle" not in rendered
    assert "alias =" not in rendered


def test_prog_gen_ast_preserves_setup_ref_and_legacy_node_shape():
    v93k = om.tester_apis.V93K(8)
    refs = om.prog_gen.start_new_flow("main", None, None, None)

    ts = v93k.new_test_suite("ast_suite")
    ts.set_attr("customRef", SetupRef("pkg.AstValue"))
    ts.set_attr("customRef", None)
    ts.set_attr("pattern", "legacy_pat")

    om.prog_gen.end_flow(refs)

    ast = pickle.loads(bytes(om.prog_gen.ast()))
    expected_legacy_keys = {"attrs", "info", "meta", "children"}
    assert set(ast.keys()) == expected_legacy_keys

    set_attr_nodes = []

    def walk(node):
        attrs = node["attrs"]
        if isinstance(attrs, tuple) and len(attrs) == 2 and attrs[0] == "SetAttr":
            set_attr_nodes.append(node)
        else:
            assert set(node.keys()) == expected_legacy_keys
        for child in node["children"]:
            walk(child)

    walk(ast)
    custom_nodes = [n for n in set_attr_nodes if n["attrs"][1][1] == "customRef"]
    assert len(custom_nodes) == 2

    typed_node, clear_node = custom_nodes
    assert set(typed_node.keys()) == expected_legacy_keys | {"setup_ref_value"}
    assert typed_node["setup_ref_value"] == ("Single", {"reference": "pkg.AstValue"})
    assert set(clear_node.keys()) == expected_legacy_keys
    assert "setup_ref_value" not in clear_node
    assert clear_node["attrs"][1][2] is None

    legacy_pat_nodes = [n for n in set_attr_nodes if n["attrs"][1][1] == "pattern"]
    assert len(legacy_pat_nodes) == 1
    assert set(legacy_pat_nodes[0].keys()) == expected_legacy_keys
