"""Test-program generation helpers."""

from origen_metal import _origen_metal

SetupRef = _origen_metal.prog_gen.SetupRef


def setup_ref(reference):
    """Create a typed ``SetupRef`` attribute value for test-program generation.

    On V93K SMT8, an attribute assigned a ``SetupRef`` renders directly as
    ``<attr> = setupRef(<reference>);`` without quoting the value or prepending
    ``patterns.`` / ``specs.``.
    """
    return SetupRef(reference)


def set_flow_visualization(enabled=True):
    """Enable or disable interactive flow visualization artifacts.

    When enabled, program generation writes ``*.flow.json`` and
    ``*.flow.html`` files under the tester output's ``flow_visualizations``
    directory. The HTML is self-contained and test nodes open their effective
    test-method parameter library.
    """
    _origen_metal.prog_gen.set_flow_visualization(enabled)


__all__ = ["SetupRef", "setup_ref", "set_flow_visualization"]
