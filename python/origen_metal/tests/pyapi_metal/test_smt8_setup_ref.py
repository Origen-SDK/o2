"""Tests for first-class setupRef(...) attribute values on V93K SMT8."""

import json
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
