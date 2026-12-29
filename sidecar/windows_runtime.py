"""Normalize NumPy's wheel-local VC dependency when assembling the Windows ZIP.

Only two unsigned NumPy build copies in the PyInstaller work directory are
produced here. The installed wheel and the Microsoft runtime are never edited.
NumPy is redistributed under the BSD terms in THIRD_PARTY.txt.
"""
import re
from pathlib import Path
import pefile

VC = re.compile(r"^(?:msvc[pr]|vcruntime|concrt|vcomp|vccorlib|vcamp|ucrtbase|api-ms-win-crt-).*\.dll$", re.I)
ALIAS = re.compile(rb"msvcp140-[0-9a-f]{32}\.dll", re.I)


def imports(pe):
    pe.parse_data_directories(directories=[
        pefile.DIRECTORY_ENTRY["IMAGE_DIRECTORY_ENTRY_IMPORT"],
        pefile.DIRECTORY_ENTRY["IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT"],
    ])
    yield from getattr(pe, "DIRECTORY_ENTRY_IMPORT", ())
    yield from getattr(pe, "DIRECTORY_ENTRY_DELAY_IMPORT", ())


def system_runtime(entries, build):
    work = Path(build) / "numpy-system-runtime"
    work.mkdir(parents=True, exist_ok=True)
    changed = set()
    for name, source, kind in entries:
        dest = Path(name)
        if VC.match(dest.name):
            continue
        if dest.suffix.lower() in {".exe", ".dll", ".pyd"}:
            with pefile.PE(source, fast_load=True) as pe:
                for entry in imports(pe):
                    if not ALIAS.fullmatch(entry.dll):
                        continue
                    module = dest.name.split(".")[0]
                    if dest.parts[0] != "numpy" or module not in {"_pocketfft_umath", "_multiarray_umath"}:
                        raise RuntimeError("Unexpected wheel-local VC import")
                    if pe.OPTIONAL_HEADER.DATA_DIRECTORY[4].Size:
                        raise RuntimeError("Expected an unsigned NumPy wheel extension")
                    # Reuse its existing import-name slot. No change to code or exports.
                    original = Path(source).read_bytes()
                    start = pe.get_offset_from_rva(entry.struct.Name)
                    stop = start + len(entry.dll)
                    if original[start:stop] != entry.dll or original[stop] != 0:
                        raise RuntimeError("Unexpected import layout")
                    copy = work / dest.name
                    system = b"MSVCP140.dll".ljust(stop - start, b"\0")
                    copy.write_bytes(original[:start] + system + original[stop:])
                    with pefile.PE(str(copy), fast_load=True) as check:
                        names = [i.dll.lower() for i in imports(check)]
                        if b"msvcp140.dll" not in names or any(ALIAS.fullmatch(n) for n in names):
                            raise RuntimeError("System import verification failed")
                    changed.add(module)
                    source = str(copy)
        yield name, source, kind
    if changed != {"_pocketfft_umath", "_multiarray_umath"}:
        raise RuntimeError("Recheck native imports when changing the pinned NumPy wheel")

