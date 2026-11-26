"""Turns the "schrink.exe + 0x1234" lines of a crash log into function names and lines.

    python symbolize.py crash.log [folder with schrink.exe and schrink.pdb]

The folder defaults to target/release. The exe and pdb must be from the same build as the
one that crashed, so keep both for every release you publish. Windows only (uses dbghelp).
"""
import ctypes
import re
import sys
from ctypes import wintypes
from pathlib import Path


class Symbol(ctypes.Structure):
    _fields_ = [
        ("SizeOfStruct", wintypes.ULONG), ("TypeIndex", wintypes.ULONG),
        ("Reserved", ctypes.c_uint64 * 2), ("Index", wintypes.ULONG), ("Size", wintypes.ULONG),
        ("ModBase", ctypes.c_uint64), ("Flags", wintypes.ULONG), ("Value", ctypes.c_uint64),
        ("Address", ctypes.c_uint64), ("Register", wintypes.ULONG), ("Scope", wintypes.ULONG),
        ("Tag", wintypes.ULONG), ("NameLen", wintypes.ULONG), ("MaxNameLen", wintypes.ULONG),
        ("Name", ctypes.c_char * 1024),
    ]


class Line(ctypes.Structure):
    _fields_ = [
        ("SizeOfStruct", wintypes.DWORD), ("Key", ctypes.c_void_p), ("LineNumber", wintypes.DWORD),
        ("FileName", ctypes.c_char_p), ("Address", ctypes.c_uint64),
    ]


def main() -> None:
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    log = Path(sys.argv[1]).read_text(encoding="utf-8", errors="replace")
    folder = Path(sys.argv[2] if len(sys.argv) > 2 else Path(__file__).parent / "target" / "release")
    exe = folder / "schrink.exe"
    if not (folder / "schrink.pdb").exists():
        sys.exit(f"schrink.pdb not found in {folder}")

    dbghelp = ctypes.WinDLL("dbghelp")
    dbghelp.SymLoadModuleEx.restype = ctypes.c_uint64
    process = ctypes.c_void_p(0x5C4)  # any unique value identifies the session
    dbghelp.SymSetOptions(0x2 | 0x10)  # undecorated names, line numbers
    if not dbghelp.SymInitialize(process, str(folder).encode(), False):
        sys.exit("dbghelp could not start")
    base = 0x1_0000_0000
    if not dbghelp.SymLoadModuleEx(process, None, str(exe).encode(), None,
                                   ctypes.c_uint64(base), exe.stat().st_size, None, 0):
        sys.exit("could not load schrink.exe symbols")

    def describe(offset: int) -> str:
        address = ctypes.c_uint64(base + offset)
        sym = Symbol(SizeOfStruct=ctypes.sizeof(Symbol) - 1024, MaxNameLen=1024)
        displacement = ctypes.c_uint64()
        if not dbghelp.SymFromAddr(process, address, ctypes.byref(displacement), ctypes.byref(sym)):
            return "?"
        text = sym.Name.decode(errors="replace")
        line = Line(SizeOfStruct=ctypes.sizeof(Line))
        line_disp = wintypes.DWORD()
        if dbghelp.SymGetLineFromAddr64(process, address, ctypes.byref(line_disp), ctypes.byref(line)):
            text += f"  ({line.FileName.decode(errors='replace')}:{line.LineNumber})"
        return text

    for row in log.splitlines():
        m = re.search(r"schrink\.exe \+ 0x([0-9A-Fa-f]+)", row)
        print(f"{row}   {describe(int(m.group(1), 16))}" if m else row)


if __name__ == "__main__":
    main()
