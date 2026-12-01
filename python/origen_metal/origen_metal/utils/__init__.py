"""
This module contains low-level APIs that are very generic and could be used in many
different applications.
"""

from . import revision_control
from .revision_control import RevisionControlAPI

rc = revision_control


def write_files_with_digests(items):
    """Write ``(dest_path, content)`` pairs in parallel while releasing the GIL.

    Parent directories are created as needed. ``content`` may be ``str``
    (UTF-8 encoded) or ``bytes``. Returns ``(dest_path, sha256_hex)`` pairs
    in the same order as ``items``.
    """
    from origen_metal import _origen_metal

    return _origen_metal.utils.write_files_with_digests(items)
