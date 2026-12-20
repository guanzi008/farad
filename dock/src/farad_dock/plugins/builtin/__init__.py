"""Built-in first-party Farad Dock plugins."""

from __future__ import annotations

from .boot_media import BootMediaPlugin
from .emulator_studio import EmulatorStudioPlugin
from .radio_bridges import RadioBridgesPlugin
from .table_inspector import TableInspectorPlugin

BUILTIN_PLUGINS = (
    BootMediaPlugin,
    EmulatorStudioPlugin,
    RadioBridgesPlugin,
    TableInspectorPlugin,
)

__all__ = [
    "BUILTIN_PLUGINS",
    "BootMediaPlugin",
    "EmulatorStudioPlugin",
    "RadioBridgesPlugin",
    "TableInspectorPlugin",
]
