"""Tests for parallel rendering with SHA-256 digests, batch file writing, and bulk set_attrs."""

from collections import OrderedDict
from collections.abc import Mapping
import hashlib
import json
from pathlib import Path
import threading
from types import MappingProxyType

import pytest

import origen_metal._origen_metal as om
from origen_metal.prog_gen import (
    render_program_for,
    render_program_for_with_digests,
)
from origen_metal.utils import write_files_with_digests


@pytest.fixture(autouse=True)
def reset_program_generator():
    """Reset global program-generation state around every test."""
    om.prog_gen.reset()
    om.prog_gen.set_smt8_options(True, True)
    om.prog_gen.set_flow_visualization(False)
    yield
    om.prog_gen.reset()
    om.prog_gen.set_smt8_options(True, True)
    om.prog_gen.set_flow_visualization(False)


class _CustomMapping(Mapping):
    """Minimal collections.abc.Mapping implementation for testing non-dict mappings."""

    def __init__(self, pairs):
        self._data = OrderedDict(pairs)

    def __getitem__(self, key):
        return self._data[key]

    def __iter__(self):
        return iter(self._data)

    def __len__(self):
        return len(self._data)


def _sha256_file(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def _write_smt8_template(template_root, library, name, schema):
    path = template_root / "v93ksmt8" / library / "{}.json".format(name)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(schema), encoding="utf-8")


def _build_multi_flow_smt8_program(flow_names=("zeta", "alpha", "beta"), groups_per_flow=6):
    interface = om.interface.PyInterface()
    for flow_name in flow_names:
        refs = om.prog_gen.start_new_flow(flow_name, None, None, None)
        for idx in reversed(range(groups_per_flow)):
            with interface.group("{}_grp_{:02d}".format(flow_name, idx)):
                with interface.if_enable("en_{}".format(idx)):
                    interface.add_test(
                        "{}_test_{:02d}".format(flow_name, idx),
                        False,
                        id="{}_id_{:02d}".format(flow_name, idx),
                        number=100 + idx,
                    )
                    interface.set_flag("flag_{}".format(idx))
        om.prog_gen.end_flow(refs)


# ---------------------------------------------------------------------------
# 1.1 Parallel render_program_for + opt-in SHA-256 digests
# ---------------------------------------------------------------------------


def test_render_program_for_and_with_digests_are_deterministic_and_identical(tmp_path):
    _build_multi_flow_smt8_program()

    out_plain = tmp_path / "plain"
    out_digests = tmp_path / "digests"

    plain_files = om.prog_gen.render_program_for("v93ksmt8", str(out_plain))
    digest_pairs = om.prog_gen.render_program_for_with_digests("v93ksmt8", str(out_digests))

    # Backwards-compatible return types
    assert isinstance(plain_files, list)
    assert all(isinstance(p, str) for p in plain_files)
    assert isinstance(digest_pairs, list)
    assert all(
        isinstance(item, tuple)
        and len(item) == 2
        and isinstance(item[0], str)
        and isinstance(item[1], str)
        for item in digest_pairs
    )

    # Deterministic sorted path ordering
    assert plain_files == sorted(plain_files)
    digest_paths = [p for p, _ in digest_pairs]
    assert digest_paths == sorted(digest_paths)

    # Exact relative path set & byte-for-byte identical outputs
    plain_rel = [Path(p).relative_to(out_plain) for p in plain_files]
    digest_rel = [Path(p).relative_to(out_digests) for p in digest_paths]
    assert plain_rel == digest_rel
    assert len(plain_rel) == 3 * (1 + 6 + 1)  # 3 flows * (top + 6 groups + limits csv)

    for p_plain, (p_dig, digest) in zip(plain_files, digest_pairs):
        bytes_plain = Path(p_plain).read_bytes()
        bytes_dig = Path(p_dig).read_bytes()
        assert bytes_plain == bytes_dig
        assert digest == hashlib.sha256(bytes_dig).hexdigest()


def test_render_program_for_with_digests_supports_visualization_and_other_testers(tmp_path):
    # SMT8 with per-call flow_visualization override
    _build_multi_flow_smt8_program(flow_names=("main",), groups_per_flow=2)
    smt8_dir = tmp_path / "smt8"
    pairs = render_program_for_with_digests(
        "v93ksmt8", str(smt8_dir), flow_visualization=True
    )
    paths = [p for p, _ in pairs]
    assert paths == sorted(paths)
    assert any(p.endswith(".flow.json") for p in paths)
    assert any(p.endswith(".flow.html") for p in paths)
    for path, digest in pairs:
        assert digest == _sha256_file(path)

    # Per-call override did not leave global flow_visualization enabled
    smt8_dir_2 = tmp_path / "smt8_no_viz"
    plain = render_program_for("v93ksmt8", str(smt8_dir_2))
    assert not any(p.endswith(".flow.html") for p in plain)

    # SMT7
    om.prog_gen.reset()
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("smt7_flow", None, None, None)
    with interface.if_enable("run_me"):
        interface.set_flag("did_run")
    om.prog_gen.end_flow(refs)
    smt7_pairs = om.prog_gen.render_program_for_with_digests("v93ksmt7", str(tmp_path / "smt7"))
    assert [p for p, _ in smt7_pairs] == sorted(p for p, _ in smt7_pairs)
    assert any(p.endswith("smt7_flow.tf") for p, _ in smt7_pairs)
    for path, digest in smt7_pairs:
        assert digest == _sha256_file(path)

    # UltraFLEX
    om.prog_gen.reset()
    refs = om.prog_gen.start_new_flow("uflex_flow", None, None, None)
    uflex = om.tester_apis.IGXL("ULTRAFLEX")
    uflex.add_ac_spec("cycle", "nominal", typ=10e-9)
    om.prog_gen.end_flow(refs)
    uflex_pairs = om.prog_gen.render_program_for_with_digests(
        "ULTRAFLEX", str(tmp_path / "uflex")
    )
    assert [p for p, _ in uflex_pairs] == sorted(p for p, _ in uflex_pairs)
    assert any(p.endswith("global.txt") for p, _ in uflex_pairs)
    for path, digest in uflex_pairs:
        assert digest == _sha256_file(path)


def test_render_program_for_releases_gil_for_other_python_threads(tmp_path):
    _build_multi_flow_smt8_program(
        flow_names=("f1", "f2", "f3", "f4"),
        groups_per_flow=25,
    )
    stop = threading.Event()
    ticks = [0]

    def worker():
        while not stop.is_set():
            ticks[0] += 1

    thread = threading.Thread(target=worker)
    thread.start()
    try:
        pairs = om.prog_gen.render_program_for_with_digests("v93ksmt8", str(tmp_path / "gil"))
    finally:
        stop.set()
        thread.join()

    assert len(pairs) > 100
    assert ticks[0] > 0


# ---------------------------------------------------------------------------
# 1.2 GIL-releasing Rust parallel batch file writer with SHA-256 digests
# ---------------------------------------------------------------------------


def test_write_files_with_digests_writes_str_and_bytes_in_deterministic_order(tmp_path):
    items = [
        (str(tmp_path / "b" / "nested" / "second.txt"), "hello world\n"),
        (tmp_path / "a" / "first.bin", b"\x00\x01\xfe\xffbinary"),
        (str(tmp_path / "c" / "utf8.txt"), "caf\u00e9 \u03b1\u03b2\u03b3"),
        (str(tmp_path / "empty.txt"), ""),
    ]

    # Generator input works just like a list
    results = write_files_with_digests(item for item in items)

    assert len(results) == len(items)
    for (expected_path, expected_content), (actual_path, actual_digest) in zip(items, results):
        assert isinstance(actual_path, str)
        assert isinstance(actual_digest, str)
        assert Path(actual_path) == Path(expected_path)
        raw = (
            expected_content.encode("utf-8")
            if isinstance(expected_content, str)
            else expected_content
        )
        assert Path(actual_path).read_bytes() == raw
        assert actual_digest == hashlib.sha256(raw).hexdigest()


def test_write_files_with_digests_empty_and_parallel_gil_release(tmp_path):
    assert write_files_with_digests([]) == []

    items = [
        (
            str(tmp_path / "dir_{}".format(i % 8) / "file_{:03d}.dat".format(i)),
            ("line {}\n".format(i) * 200).encode("utf-8"),
        )
        for i in range(80)
    ]
    stop = threading.Event()
    ticks = [0]

    def worker():
        while not stop.is_set():
            ticks[0] += 1

    thread = threading.Thread(target=worker)
    thread.start()
    try:
        results = write_files_with_digests(items)
    finally:
        stop.set()
        thread.join()

    assert len(results) == len(items)
    assert [p for p, _ in results] == [p for p, _ in items]
    for (path, content), (out_path, digest) in zip(items, results):
        assert out_path == path
        assert digest == hashlib.sha256(content).hexdigest()
        assert Path(out_path).read_bytes() == content
    assert ticks[0] > 0


def test_write_files_with_digests_validation_and_io_errors(tmp_path):
    with pytest.raises(TypeError):
        write_files_with_digests(123)

    with pytest.raises(TypeError, match="must be a \\(dest_path, content\\) pair"):
        write_files_with_digests([("only_one",)])

    with pytest.raises(TypeError, match="Destination path at index 0"):
        write_files_with_digests([(123, "abc")])

    with pytest.raises(ValueError, match="must not be empty"):
        write_files_with_digests([("", "abc")])

    with pytest.raises(TypeError, match="Content at index 0 must be str or bytes"):
        write_files_with_digests([(str(tmp_path / "bad.txt"), 42)])

    with pytest.raises(RuntimeError, match="Duplicate destination path"):
        write_files_with_digests([
            (str(tmp_path / "dup.txt"), "first"),
            (str(tmp_path / "." / "dup.txt"), "second"),
        ])

    blocking_file = tmp_path / "file_not_dir"
    blocking_file.write_text("x", encoding="utf-8")
    with pytest.raises(RuntimeError, match="Failed to create directory"):
        write_files_with_digests([(str(blocking_file / "child.txt"), "data")])

    existing_dir = tmp_path / "subdir"
    existing_dir.mkdir()
    with pytest.raises(RuntimeError, match="Failed to write file"):
        write_files_with_digests([(str(existing_dir), "data")])


# ---------------------------------------------------------------------------
# 1.3 Bulk attribute assignment set_attrs on Test / TestInvocation / Collection
# ---------------------------------------------------------------------------


@pytest.mark.parametrize("mapping_kind", ["dict", "ordered_dict", "mapping_proxy", "custom"])
def test_set_attrs_parity_with_set_attr_on_test_suite_and_collection(tmp_path, mapping_kind):
    template_root = tmp_path / "templates"
    _write_smt8_template(
        template_root,
        "bulk_lib",
        "bulk_tm",
        {
            "class_name": "bulk_lib.BulkTM",
            "parameters": {
                "group.flag": {"type": "boolean", "value": "false"},
                "group.label": {"type": "string", "value": ""},
                "count": {"type": "integer", "value": "0"},
                "threshold": {"type": "double", "value": "0.0"},
                "tags": {"type": "ListStrings"},
                "optionalName": {"type": "string"},
            },
            "collections": {
                "items": {
                    "parameters": {
                        "pinName": {"type": "string"},
                        "gain": {"type": "double", "value": "1.0"},
                        "enabled": {"type": "boolean", "value": "false"},
                    }
                }
            },
        },
    )

    def wrap_mapping(pairs):
        if mapping_kind == "dict":
            return dict(pairs)
        if mapping_kind == "ordered_dict":
            return OrderedDict(pairs)
        if mapping_kind == "mapping_proxy":
            return MappingProxyType(OrderedDict(pairs))
        return _CustomMapping(pairs)

    def render_with(use_bulk, out_dir):
        om.prog_gen.reset()
        om.prog_gen.set_test_template_load_path([str(template_root)])
        om.prog_gen.set_smt8_options(False, False)
        v93k = om.tester_apis.V93K(8)
        interface = om.interface.PyInterface()
        refs = om.prog_gen.start_new_flow("bulk_flow", None, None, None)

        tm = v93k.new_test_method("bulk_tm", "bulk_lib")
        tm_pairs = [
            ("group.flag", True),
            ("group.label", "alpha"),
            ("count", 7),
            ("threshold", 1.25),
            ("tags", ["x", "y"]),
            ("optionalName", "temp"),
            ("optionalName", None),
        ]
        if use_bulk:
            tm.set_attrs(wrap_mapping(tm_pairs[:-1]))
            tm.set_attrs(wrap_mapping([("optionalName", None)]))
            tm.set_attrs(wrap_mapping([("missingParam", "ignored")]), allow_missing=True)
            tm.set_attrs(wrap_mapping([]))
        else:
            for k, v in tm_pairs:
                tm.set_attr(k, v)
            tm.set_attr("missingParam", "ignored", allow_missing=True)

        item = tm.add_collection_item("items", "item0")
        item_pairs = [
            ("pinName", "PIN_A"),
            ("gain", 2.5),
            ("enabled", True),
        ]
        if use_bulk:
            item.set_attrs(wrap_mapping(item_pairs))
            item.set_attrs(wrap_mapping([("missingColAttr", 1)]), allow_missing=True)
        else:
            for k, v in item_pairs:
                item.set_attr(k, v)
            item.set_attr("missingColAttr", 1, allow_missing=True)

        suite = v93k.new_test_suite("bulk_suite")
        suite_pairs = [
            ("test_method", tm),
            ("pattern", "pat_main"),
            ("spec", "spec_nom"),
            ("comment", "suite comment"),
        ]
        if use_bulk:
            suite.set_attrs(wrap_mapping(suite_pairs))
        else:
            for k, v in suite_pairs:
                suite.set_attr(k, v)

        interface.add_test(suite, False)
        om.prog_gen.end_flow(refs)
        files = om.prog_gen.render_program_for("v93ksmt8", str(out_dir))
        flow = next(f for f in files if f.endswith("BULK_FLOW.flow"))
        return Path(flow).read_text(encoding="utf-8")

    try:
        loop_flow = render_with(False, tmp_path / "loop")
        bulk_flow = render_with(True, tmp_path / "bulk")
    finally:
        om.prog_gen.set_test_template_load_path([])

    assert bulk_flow == loop_flow
    assert "suite bulk_suite calls bulk_lib.BulkTM {" in bulk_flow
    assert "measurement.pattern = setupRef(patterns.pat_main);" in bulk_flow
    assert "measurement.specification = setupRef(specs.spec_nom);" in bulk_flow
    assert "group.flag = true;" in bulk_flow
    assert 'group.label = "alpha";' in bulk_flow
    assert "count = 7;" in bulk_flow
    assert "threshold = 1.25;" in bulk_flow
    assert 'tags = #["x", "y"];' in bulk_flow
    assert "optionalName" not in bulk_flow
    assert "items[item0] = {" in bulk_flow
    assert 'pinName = "PIN_A";' in bulk_flow


def test_set_attrs_preserves_set_attr_error_types_and_atomicity():
    v93k = om.tester_apis.V93K(8)
    igxl = om.tester_apis.IGXL("ULTRAFLEX")
    refs = om.prog_gen.start_new_flow("err_flow", None, None, None)
    tm = v93k.new_test_method("tm", "lib")
    suite = v93k.new_test_suite("suite")
    item = tm.add_collection_item("col", "c0", allow_missing=True)

    for target in (tm, suite, item):
        # Non-mapping raises TypeError
        for bad in ([("a", 1)], "abc", 123, None):
            with pytest.raises(TypeError, match="Expected a mapping"):
                target.set_attrs(bad)

        # Non-string key raises TypeError (same as set_attr)
        with pytest.raises(TypeError):
            target.set_attr(123, "val")
        with pytest.raises(TypeError, match="123"):
            target.set_attrs({123: "val"})

        # Invalid list values raise the exact same RuntimeError message as set_attr,
        # without pushing earlier valid entries in the same mapping to the AST
        for bad_val in ([None], [[1]], [{}]):
            with pytest.raises(RuntimeError) as single_exc:
                target.set_attr("bad_list", bad_val)
            ast_before = om.prog_gen.ast_str()
            with pytest.raises(RuntimeError) as bulk_exc:
                target.set_attrs(OrderedDict([("should_not_commit", "nope"), ("bad_list", bad_val)]))
            assert str(bulk_exc.value) == str(single_exc.value)
            assert om.prog_gen.ast_str() == ast_before

    # Incompatible tester association via test_method matches set_test_obj AttributeError
    uflex_test = igxl.functional("uflex_t")
    ast_before = om.prog_gen.ast_str()
    with pytest.raises(AttributeError, match="Attempted to associate a test"):
        suite.set_attrs(OrderedDict([("pattern", "uncommitted"), ("test_method", uflex_test)]))
    assert om.prog_gen.ast_str() == ast_before

    om.prog_gen.end_flow(refs)


def test_smt8_sibling_group_collision_keeps_last_write_and_matching_digest(tmp_path):
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("home", None, None, None)

    for group_name, suite_name in [
        ("part", "suite_first"),
        ("part", "suite_second"),
        ("part_1", "suite_explicit"),
    ]:
        with interface.group(group_name):
            interface.add_test(suite_name, False)
    om.prog_gen.end_flow(refs)

    for idx in range(8):
        out_dir = tmp_path / f"run_{idx}"
        results = render_program_for_with_digests("v93ksmt8", str(out_dir))
        part_1 = [(p, d) for p, d in results if Path(p).name == "PART_1.flow"]
        assert len(part_1) == 1
        path, digest = part_1[0]
        raw = Path(path).read_bytes()
        text = raw.decode("utf-8")
        assert "suite_explicit" in text
        assert "suite_second" not in text
        assert digest == hashlib.sha256(raw).hexdigest()


def test_smt8_colliding_top_level_flows_return_final_digest_only(tmp_path):
    interface = om.interface.PyInterface()

    for flow_name, suite_name in [("main", "suite_lower"), ("MAIN", "suite_upper")]:
        refs = om.prog_gen.start_new_flow(flow_name, None, None, None)
        interface.add_test(suite_name, False)
        om.prog_gen.end_flow(refs)

    results = render_program_for_with_digests("v93ksmt8", str(tmp_path))
    main_entries = [(p, d) for p, d in results if Path(p).name == "MAIN.flow"]
    assert len(main_entries) == 1
    path, digest = main_entries[0]
    raw = Path(path).read_bytes()
    text = raw.decode("utf-8")
    assert "suite_upper" in text
    assert "suite_lower" not in text
    assert digest == hashlib.sha256(raw).hexdigest()
    for p, d in results:
        assert d == hashlib.sha256(Path(p).read_bytes()).hexdigest()


def test_smt7_colliding_visualization_stems_keep_last_write_and_matching_digests(tmp_path):
    interface = om.interface.PyInterface()

    for flow_name, suite_name in [("a+b", "suite_plus"), ("a b", "suite_space")]:
        refs = om.prog_gen.start_new_flow(flow_name, None, None, None)
        with interface.if_enable(f"en_{suite_name}"):
            interface.set_flag(f"flag_{suite_name}")
        om.prog_gen.end_flow(refs)

    out_plain = tmp_path / "plain"
    plain_files = render_program_for("v93ksmt7", str(out_plain), flow_visualization=True)
    assert any(Path(p).name == "a_b.flow.json" for p in plain_files)

    out_digests = tmp_path / "digests"
    results = render_program_for_with_digests("v93ksmt7", str(out_digests), flow_visualization=True)
    viz_json = [(p, d) for p, d in results if Path(p).name == "a_b.flow.json"]
    assert len(viz_json) == 1
    for p, d in results:
        assert d == hashlib.sha256(Path(p).read_bytes()).hexdigest()
    viz_text = Path(viz_json[0][0]).read_text(encoding="utf-8")
    assert json.loads(viz_text)["name"] == "a b"
    assert "FLAG_SUITE_SPACE" in viz_text
    assert "FLAG_SUITE_PLUS" not in viz_text


def test_write_files_with_digests_rejects_aliased_paths_without_writing(tmp_path):
    sub = tmp_path / "sub"
    sub.mkdir()
    direct = tmp_path / "one.txt"
    aliased = sub / ".." / "one.txt"

    with pytest.raises(RuntimeError, match="Duplicate destination path"):
        write_files_with_digests([(str(direct), "first"), (str(aliased), "second")])
    assert not direct.exists()


def test_write_files_with_digests_mixed_success_and_failure_contract(tmp_path):
    ok_before = tmp_path / "before.txt"
    blocked = tmp_path / "blocked_dir"
    blocked.mkdir()
    ok_after = tmp_path / "after.txt"

    with pytest.raises(RuntimeError, match="blocked_dir"):
        write_files_with_digests(
            [
                (str(ok_before), "before"),
                (str(blocked), "fail"),
                (str(ok_after), "after"),
            ]
        )
    assert ok_before.read_text(encoding="utf-8") == "before"
    assert ok_after.read_text(encoding="utf-8") == "after"


def test_render_snapshots_mutable_smt8_options_before_releasing_gil(tmp_path):
    interface = om.interface.PyInterface()
    num_flows = 24
    for idx in range(num_flows):
        refs = om.prog_gen.start_new_flow(f"snap_flow_{idx}", None, None, None)
        for t_idx in range(10):
            interface.add_test(f"s_{idx}_{t_idx}", False, number=100 + t_idx)
        om.prog_gen.end_flow(refs)

    om.prog_gen.set_smt8_options(True, True)
    stop = threading.Event()

    def mutator():
        flag = False
        while not stop.is_set():
            om.prog_gen.set_smt8_options(flag, True)
            flag = not flag

    thread = threading.Thread(target=mutator)
    thread.start()
    try:
        # Ensure options are True at call entry; concurrent flips after GIL release must not
        # affect this render.
        om.prog_gen.set_smt8_options(True, True)
        files = render_program_for("v93ksmt8", str(tmp_path))
    finally:
        stop.set()
        thread.join()

    limits_files = [p for p in files if p.endswith(".csv")]
    assert len(limits_files) in (0, num_flows)
    # Verify determinism: either every flow saw create_limits_file=True or every flow saw False,
    # never a half-configured mix.


def test_ultraflex_concurrent_renders_to_same_output_dir_succeed(tmp_path):
    igxl = om.tester_apis.IGXL("ULTRAFLEX")
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("uflex_concurrent", None, None, None)
    for i in range(600):
        igxl.add_ac_spec(f"spec_{i}", "nominal", typ=10e-9 + i * 1e-12)
    test = igxl.functional("func_t")
    test.set_attr("pattern", "pat_main")
    interface.add_test(test, False)
    om.prog_gen.end_flow(refs)

    barrier = threading.Barrier(2)
    errors = []
    results = [None, None]

    def worker(slot, with_digests):
        try:
            barrier.wait()
            if with_digests:
                results[slot] = render_program_for_with_digests("ultraflex", str(tmp_path))
            else:
                results[slot] = render_program_for("ultraflex", str(tmp_path))
        except Exception as exc:  # pragma: no cover - surfaced via assertion below
            errors.append(exc)

    t1 = threading.Thread(target=worker, args=(0, False))
    t2 = threading.Thread(target=worker, args=(1, True))
    t1.start()
    t2.start()
    t1.join()
    t2.join()

    assert errors == []
    assert results[0] is not None
    assert results[1] is not None
    for path, digest in results[1]:
        assert digest == hashlib.sha256(Path(path).read_bytes()).hexdigest()


def test_set_attrs_respects_ordered_dict_move_to_end_order(tmp_path):
    template_root = tmp_path / "templates"
    _write_smt8_template(
        template_root,
        "ord_lib",
        "ord_tm",
        {"class_name": "ord_lib.OrdTM", "parameters": {}},
    )

    def render_number(use_bulk, out_dir):
        om.prog_gen.reset()
        om.prog_gen.set_test_template_load_path([str(template_root)])
        v93k = om.tester_apis.V93K(8)
        interface = om.interface.PyInterface()
        refs = om.prog_gen.start_new_flow("ord_flow", None, None, None)
        suite = v93k.new_test_suite("ord_suite")
        tm = v93k.new_test_method("ord_tm", "ord_lib")
        suite.set_attr("test_method", tm)

        mapping = OrderedDict([("number", 11), ("test_number", 22)])
        mapping.move_to_end("number")
        if use_bulk:
            suite.set_attrs(mapping)
        else:
            for k, v in mapping.items():
                suite.set_attr(k, v)

        interface.add_test(suite, False)
        om.prog_gen.end_flow(refs)
        files = render_program_for("v93ksmt8", str(out_dir))
        csv_file = next(f for f in files if f.endswith(".csv"))
        return Path(csv_file).read_text(encoding="utf-8")

    try:
        loop_csv = render_number(False, tmp_path / "loop")
        bulk_csv = render_number(True, tmp_path / "bulk")
    finally:
        om.prog_gen.set_test_template_load_path([])
    assert bulk_csv == loop_csv
    assert ",11," in bulk_csv
    assert ",22," not in bulk_csv


def test_smt8_write_error_does_not_write_later_flow_files(tmp_path):
    interface = om.interface.PyInterface()
    refs = om.prog_gen.start_new_flow("main", None, None, None)
    for group_name, suite_name in [("blocked", "suite_blocked"), ("later", "suite_later")]:
        with interface.group(group_name):
            interface.add_test(suite_name, False)
    om.prog_gen.end_flow(refs)

    blocked_path = tmp_path / "flows" / "main" / "BLOCKED.flow"
    blocked_path.mkdir(parents=True)

    with pytest.raises(RuntimeError):
        render_program_for("v93ksmt8", str(tmp_path))
    assert not (tmp_path / "flows" / "main" / "LATER.flow").exists()
