#!/usr/bin/env python3
"""Write a Finder layout .DS_Store into a mounted Shotori volume.

Finder automation (AppleScript) needs interactive consent, which CI and
headless shells do not have. Generating the .DS_Store directly keeps the
release image identical everywhere: window bounds, icon grid and the
background alias are derived from the same constants as the artwork.
"""

import argparse
import ctypes
import os
import plistlib
import struct
import sys

# Buddy allocator block addresses for the single-leaf .DS_Store layout
# below. They are deterministic for this fixed record set: the metadata
# block sits at 0x800 (width 11), the superblock at 0x20 (width 5) and the
# leaf node at 0x2000 (width 13).
METADATA_OFFSET = 0x800
SUPERBLOCK_OFFSET = 0x20
LEAF_OFFSET = 0x2000
PAGE_SIZE = 4096
LEAF_SIZE = 8192
FILE_SIZE = 16388

# Free list after those three allocations; the metadata block keeps a full
# picture of the buddy allocator state so Finder accepts the file.
FREE_LISTS = (
    [[], [], [], [], [], []]
    + [[1 << w] for w in range(6, 11)]
    + [[], [4096], []]
    + [[1 << w] for w in range(14, 31)]
    + [[]]
)

CORE_SERVICES = (
    "/System/Library/Frameworks/CoreServices.framework/Frameworks/"
    "CarbonCore.framework/CarbonCore"
)


class FSRef(ctypes.Structure):
    _fields_ = [("opaque", ctypes.c_ubyte * 80)]


def load_carbon():
    lib = ctypes.CDLL(CORE_SERVICES)
    lib.FSPathMakeRefWithOptions.restype = ctypes.c_int32
    lib.FSPathMakeRefWithOptions.argtypes = [
        ctypes.c_char_p,
        ctypes.c_uint32,
        ctypes.POINTER(FSRef),
        ctypes.c_void_p,
    ]
    lib.FSNewAlias.restype = ctypes.c_int32
    lib.FSNewAlias.argtypes = [
        ctypes.POINTER(FSRef),
        ctypes.POINTER(FSRef),
        ctypes.POINTER(ctypes.c_void_p),
    ]
    lib.GetHandleSize.restype = ctypes.c_size_t
    lib.GetHandleSize.argtypes = [ctypes.c_void_p]
    return lib


def make_ref(lib, path):
    ref = FSRef()
    status = lib.FSPathMakeRefWithOptions(
        os.fsencode(path), 0x02, ctypes.byref(ref), None
    )
    if status != 0:
        raise RuntimeError(f"FSPathMakeRefWithOptions({path}) failed: {status}")
    return ref


def alias_bytes(lib, volume_root, target):
    """Create a Finder alias targeting *target* relative to the volume."""
    if not os.path.isfile(target):
        raise FileNotFoundError(target)
    from_ref = make_ref(lib, volume_root)
    target_ref = make_ref(lib, target)
    handle = ctypes.c_void_p()
    status = lib.FSNewAlias(ctypes.byref(from_ref), ctypes.byref(target_ref), ctypes.byref(handle))
    if status != 0 or not handle.value:
        raise RuntimeError(f"FSNewAlias({target}) failed: {status}")
    size = lib.GetHandleSize(handle.value)
    data_ptr = ctypes.cast(handle, ctypes.POINTER(ctypes.c_void_p))[0]
    return ctypes.string_at(data_ptr, size)


def blob_plist(value):
    return plistlib.dumps(value, fmt=plistlib.FMT_BINARY)


def encode_entry(filename, code, typecode, value):
    utf16 = filename.encode("utf-16be")
    out = bytearray()
    out += struct.pack(">I", len(utf16) // 2)
    out += utf16
    out += code
    out += typecode
    if typecode == b"long":
        out += struct.pack(">I", value)
    elif typecode == b"blob":
        out += struct.pack(">I", len(value))
        out += value
    elif typecode == b"type":
        out += value
    else:
        raise ValueError(typecode)
    return bytes(out)


def build_entries(alias, args):
    window_bounds = (
        f"{{{{100, 100}}, {{{args.window_width}, {args.window_height + 28}}}}}"
    )
    bwsp = {
        "ContainerShowSidebar": False,
        "PreviewPaneVisibility": False,
        "ShowPathbar": False,
        "ShowSidebar": False,
        "ShowStatusBar": False,
        "ShowTabView": False,
        "ShowToolbar": False,
        "SidebarWidth": 180,
        "WindowBounds": window_bounds,
    }
    icvp = {
        "arrangeBy": "none",
        "backgroundColorBlue": 1.0,
        "backgroundColorGreen": 1.0,
        "backgroundColorRed": 1.0,
        "backgroundImageAlias": alias,
        "backgroundType": 2,
        "gridOffsetX": 0.0,
        "gridOffsetY": 0.0,
        "gridSpacing": 100.0,
        "iconSize": float(args.icon_size),
        "labelOnBottom": True,
        "scrollPositionX": 0.0,
        "scrollPositionY": 0.0,
        "showIconPreview": False,
        "showItemInfo": False,
        "textSize": 12.0,
        "viewOptionsVersion": 1,
    }
    entries = [
        (".", b"bwsp", b"blob", blob_plist(bwsp)),
        (".", b"icvl", b"type", b"icnv"),
        (".", b"icvp", b"blob", blob_plist(icvp)),
        (".", b"vSrn", b"long", 1),
        ("Applications", b"Iloc", b"blob", struct.pack(">IIII", *args.apps_pos, 0xFFFFFFFF, 0xFFFF0000)),
        ("Shotori.app", b"Iloc", b"blob", struct.pack(">IIII", *args.app_pos, 0xFFFFFFFF, 0xFFFF0000)),
    ]
    if args.guide:
        entries.append(
            (
                args.guide,
                b"Iloc",
                b"blob",
                struct.pack(
                    ">IIII", *args.guide_pos, 0xFFFFFFFF, 0xFFFF0000
                ),
            )
        )
    entries.sort(key=lambda e: (e[0].lower(), e[1]))
    return entries


def write_ds_store(path, entries):
    encoded = [encode_entry(*e) for e in entries]

    buf = bytearray(FILE_SIZE)
    buf[:36] = struct.pack(
        ">I4sIII16s",
        1,
        b"Bud1",
        METADATA_OFFSET,
        METADATA_OFFSET,
        METADATA_OFFSET,
        bytes.fromhex("0000100c000000870000200b00000000"),
    )
    # Superblock: root node, tree levels, record count, node count, page size.
    superblock = struct.pack(">IIIII", 2, 0, len(entries), 1, PAGE_SIZE)
    buf[SUPERBLOCK_OFFSET + 4 : SUPERBLOCK_OFFSET + 4 + len(superblock)] = superblock

    meta = bytearray()
    meta += struct.pack(">II", 3, 0)
    meta += struct.pack(">III", METADATA_OFFSET | 11, SUPERBLOCK_OFFSET | 5, LEAF_OFFSET | 13)
    meta += b"\0" * (253 * 4)
    meta += struct.pack(">I", 1)
    meta += bytes([4]) + b"DSDB" + struct.pack(">I", 1)
    for blocks in FREE_LISTS:
        meta += struct.pack(">I", len(blocks))
        if blocks:
            meta += struct.pack(f">{len(blocks)}I", *blocks)
    if len(meta) > 2048:
        raise RuntimeError("metadata block overflow")
    buf[METADATA_OFFSET + 4 : METADATA_OFFSET + 4 + len(meta)] = meta

    leaf = bytearray()
    leaf += struct.pack(">II", 0, len(encoded))
    for item in encoded:
        leaf += item
    if len(leaf) > LEAF_SIZE:
        raise RuntimeError("leaf node overflow")
    buf[LEAF_OFFSET + 4 : LEAF_OFFSET + 4 + len(leaf)] = leaf

    with open(path, "wb") as f:
        f.write(buf)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mount", help="Mounted writable volume root")
    parser.add_argument("--guide", default=None)
    parser.add_argument("--window-width", type=int, default=640)
    parser.add_argument("--window-height", type=int, default=400)
    parser.add_argument("--icon-size", type=int, default=128)
    parser.add_argument("--icon-y", type=int, default=186)
    parser.add_argument("--app-x", type=int, default=160)
    parser.add_argument("--apps-x", type=int, default=480)
    parser.add_argument("--guide-x", type=int, default=None)
    parser.add_argument("--guide-y", type=int, default=None)
    args = parser.parse_args()

    args.app_pos = (args.app_x, args.icon_y)
    args.apps_pos = (args.apps_x, args.icon_y)
    if args.guide:
        if args.guide_x is None or args.guide_y is None:
            sys.exit("--guide requires --guide-x and --guide-y")
        args.guide_pos = (args.guide_x, args.guide_y)
    else:
        if args.guide_x is not None or args.guide_y is not None:
            sys.exit("--guide-x and --guide-y require --guide")
        args.guide_pos = None

    mount = os.path.abspath(args.mount)
    background = os.path.join(mount, ".background", "background.tiff")
    required_files = [
        background,
        os.path.join(mount, "Shotori.app"),
        os.path.join(mount, "Applications"),
    ]
    if args.guide:
        required_files.append(os.path.join(mount, args.guide))
    for required in required_files:
        if not os.path.exists(required):
            sys.exit(f"missing layout file: {required}")

    lib = load_carbon()
    alias = alias_bytes(lib, mount, background)
    entries = build_entries(alias, args)
    write_ds_store(os.path.join(mount, ".DS_Store"), entries)
    print(f"wrote .DS_Store layout ({len(entries)} records)")


if __name__ == "__main__":
    main()
