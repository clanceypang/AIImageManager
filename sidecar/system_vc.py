"""Windows distributor initialization for the frozen scikit-learn package."""
import ctypes
import os

if os.name == "nt":
    # Search System32 only. Never load a DLL from the user's working directory.
    _runtime = [ctypes.WinDLL(name, winmode=0x800)
                for name in ("vcomp140.dll", "msvcp140.dll")]
