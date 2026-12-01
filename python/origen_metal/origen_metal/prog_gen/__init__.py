"""Test-program generation helpers."""


def set_flow_visualization(enabled=True):
    """Enable or disable interactive flow visualization artifacts.

    When enabled, program generation writes ``*.flow.json`` and
    ``*.flow.html`` files under the tester output's ``flow_visualizations``
    directory. The HTML is self-contained and test nodes open their effective
    test-method parameter library.
    """
    from origen_metal import _origen_metal

    _origen_metal.prog_gen.set_flow_visualization(enabled)


def call_external_flow(path, name=None, params=None, bypass=False, **kwargs):
    """Call an external SMT8 flow by its qualified dotted path.

    Emits a setup declaration ``flow <instance> calls <path> { ... }`` (deduplicated
    within the enclosing flow) and optional call-site parameter assignments before
    ``<instance>.execute();``, without generating a child ``.flow`` file.
    """
    from origen_metal import _origen_metal

    return _origen_metal.prog_gen.call_external_flow(
        path, name=name, params=params, bypass=bypass, **kwargs
    )


def repeat_sub_flow(name, **kwargs):
    """Re-execute an already-declared sub-flow or flow-group instance in the current flow.

    Emits ``<instance>.execute();`` (along with its input/output variable transfers and
    any condition, bin, flag, or pass/fail wrappers) without emitting a duplicate child
    ``.flow`` file or duplicate setup declaration.
    """
    from origen_metal import _origen_metal

    return _origen_metal.prog_gen.repeat_sub_flow(name, **kwargs)
