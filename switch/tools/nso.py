# SPDX-License-Identifier: MIT
"""The console's module files (switchbrew.org/wiki/NSO): reading a game's, and making ours from what the linker made."""
from __future__ import annotations

import hashlib
import struct
from pathlib import Path

PAGE = 0x1000
HEADER = 0x100
PARTS = ("code", "constants", "variables")
# In the header: where each part is described, its size in the file, and its hash.
PLACES, STORED, HASHES = (0x10, 0x20, 0x30), (0x60, 0x64, 0x68), (0xA0, 0xC0, 0xE0)

# What the linker's table is made of (the ELF format's own names).
DT_HASH, DT_STRTAB, DT_SYMTAB, DT_STRSZ, DT_INIT, DT_GNU_HASH = 4, 5, 6, 10, 12, 0x6FFFFEF5


class BadModule(ValueError):
    pass


def lz4_block(data: bytes, size: int) -> bytes:
    """What one LZ4 block unpacks to: `size` bytes."""
    out, at = bytearray(), 0

    def length(of: int) -> int:  # 15 means that more follows
        nonlocal at
        while of >= 15:
            step = data[at]
            at += 1
            of += step
            if step != 255:
                break
        return of

    while at < len(data):
        token = data[at]
        at += 1
        plain = length(token >> 4)
        out += data[at:at + plain]
        at += plain
        if at >= len(data):
            break
        back = int.from_bytes(data[at:at + 2], "little")
        at += 2
        again = length(token & 15) + 4
        if not 0 < back <= len(out) or len(out) + again > size:
            raise BadModule("its compressed data is damaged")
        start = len(out) - back
        out += out[start:start + again] if back >= again else (out[start:] * (again // back + 1))[:again]
    if len(out) != size:
        raise BadModule("its compressed data is damaged")
    return bytes(out)


def in_memory(data: bytes) -> bytes:
    """A module as it lies in memory. Takes the file as a game has it, or one that was unpacked to that already."""
    if data[:4] != b"NSO0":
        return data
    if len(data) < HEADER:
        raise BadModule("the file is cut off")
    flags, out = struct.unpack_from("<I", data, 0x0C)[0], bytearray()
    for i, name in enumerate(PARTS):
        offset, address, size = struct.unpack_from("<III", data, PLACES[i])
        stored = struct.unpack_from("<I", data, STORED[i])[0]
        packed = bool(flags >> i & 1)
        part = data[offset:offset + (stored if packed else size)]
        part = lz4_block(part, size) if packed else part
        if len(part) != size or address < len(out) or (flags >> (3 + i) & 1 and hashlib.sha256(part).digest() != data[HASHES[i]:HASHES[i] + 32]):
            raise BadModule(f"its {name} are damaged")
        out += bytes(address - len(out)) + part
    return bytes(out)


def linking(image: bytes) -> dict[int, int]:
    """The linker's table of a module in memory: tag -> value."""
    table = struct.unpack_from("<I", image, 4)[0]
    if image[table:table + 4] != b"MOD0":
        raise BadModule("this is no module for the console")
    at, tags = table + struct.unpack_from("<i", image, table + 4)[0], {}
    while (entry := struct.unpack_from("<QQ", image, at))[0]:
        tags.setdefault(*entry)
        at += 16
    return tags


def unwinding(image: bytes) -> list[int]:
    """Where the functions of a module in memory start, those without a name too, as its table for unwinding has them."""
    table = struct.unpack_from("<I", image, 4)[0]
    at = table + struct.unpack_from("<i", image, table + 0x10)[0]
    if not 0 < at <= len(image) - 12 or image[at:at + 4] != b"\x01\x1b\x03\x3b":  # the one form that compilers write
        return []
    count = struct.unpack_from("<I", image, at + 8)[0]
    if at + 12 + 8 * count > len(image):
        return []
    return [at + start for start, _entry in struct.iter_unpack("<ii", image[at + 12:at + 12 + 8 * count])]


def from_elf(elf: bytes) -> bytes:
    """The file that the console loads, from the program that src/module.ld laid out. Not compressed."""
    if elf[:6] != b"\x7fELF\x02\x01" or struct.unpack_from("<H", elf, 18)[0] != 183:
        raise BadModule("the linker didn't make a program for ARM64")
    table, count = struct.unpack_from("<Q", elf, 32)[0], struct.unpack_from("<H", elf, 56)[0]
    loaded = [s for i in range(count) if (s := struct.unpack_from("<IIQQQQQQ", elf, table + 56 * i))[0] == 1]
    if [s[1] for s in loaded] != [5, 4, 6] or loaded[0][3] or any(s[3] % PAGE for s in loaded):
        raise BadModule("the linker didn't lay the module out as src/module.ld says")
    header, files, end = bytearray(HEADER), [], HEADER
    header[:4] = b"NSO0"
    for i, (_kind, _flags, offset, address, _physical, size, room, _align) in enumerate(loaded):
        if i < 2 and room != size:
            raise BadModule(f"its {PARTS[i]} ask for more memory than they fill")
        part = elf[offset:offset + size]
        files.append(part)
        struct.pack_into("<III", header, PLACES[i], end, address, size)
        struct.pack_into("<I", header, STORED[i], size)
        header[HASHES[i]:HASHES[i] + 32] = hashlib.sha256(part).digest()
        end += size
    struct.pack_into("<I", header, 0x3C, loaded[2][6] - loaded[2][5])  # the memory after the variables, which starts as zeros
    header[0x40:0x60] = hashlib.sha256(b"".join(files)).digest()  # the module's own ID
    made = bytes(header) + b"".join(files)
    if in_memory(made)[:4] != bytes(4):
        raise BadModule("it doesn't begin with a zero, and the linker of newer games would crash on it")
    # Where the names and the symbols are, counted from the constants.
    tags, base = linking(in_memory(made)), loaded[1][3]
    symbols = struct.unpack_from("<I", in_memory(made), tags[DT_HASH] + 4)[0]
    for place, start, size in ((0x90, tags[DT_STRTAB], tags[DT_STRSZ]), (0x98, tags[DT_SYMTAB], 24 * symbols)):
        if not base <= start or start + size > base + len(files[1]):
            raise BadModule("its names are not among its constants")
        struct.pack_into("<II", header, place, start - base, size)
    return bytes(header) + b"".join(files)


def read(path: str | Path) -> bytes:
    try:
        image = in_memory(Path(path).read_bytes())
        linking(image)
        return image
    except (OSError, BadModule, struct.error, IndexError) as e:
        raise BadModule(f"{path}: {e}") from None
