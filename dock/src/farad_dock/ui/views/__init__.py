"""Modular GTK4 + Libadwaita 1.8 workspace views."""

from __future__ import annotations

from .apps import AppsView
from .backups import BackupsView
from .capture import CaptureView
from .extensions import ExtensionsView
from .files import FilesView
from .firmware import FirmwareView
from .hardware import HardwareView
from .languages import LanguagesView
from .overview import OverviewView
from .radio import RadioView
from .radio_settings import RadioSettingsView
from .scripts import ScriptsView
from .setup_wizard import RadioSetupWizard, open_setup_wizard
from .terminal import TerminalView

__all__ = [
    "AppsView",
    "BackupsView",
    "CaptureView",
    "ExtensionsView",
    "FilesView",
    "FirmwareView",
    "HardwareView",
    "LanguagesView",
    "OverviewView",
    "RadioSettingsView",
    "RadioSetupWizard",
    "RadioView",
    "ScriptsView",
    "TerminalView",
    "open_setup_wizard",
]
