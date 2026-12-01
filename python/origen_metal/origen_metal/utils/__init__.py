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

    Destination validation (empty paths and duplicate or aliased destinations)
    and parent directory creation run before any file write; if validation
    fails, no files are written. During the parallel write phase, all workers
    complete and the first error in input order is raised, so sibling files
    that succeeded may remain on disk on partial failure.
    """
    from origen_metal import _origen_metal

    return _origen_metal.utils.write_files_with_digests(items)
