# SPDX-License-Identifier: MIT
"""Predicts what the console's linker will do: which module answers each function that the game asks for by name.

It follows the published reimplementation of that linker (github.com/Thog/oss-rtld): the modules are searched in the order
in which they are loaded, each through its own hash table (the old kind or GNU's: newer games have only that one), and the first symbol that is defined and not local wins. The real
one may differ, so this is a prediction, and only the console can confirm it.

It also follows the system library's own calls, to find a function of ours that would end up calling itself. Calls through
pointers can't be followed. Only names and calls are read here, and nothing of a game is ever written anywhere.
"""
from __future__ import annotations

import bisect
import struct

import nso
from nso import DT_GNU_HASH, DT_HASH, DT_STRTAB, DT_SYMTAB

DT_PLTRELSZ, DT_PLTGOT, DT_RELA, DT_RELASZ, DT_JMPREL = 2, 3, 7, 8, 23
R_ABS64, R_GLOB_DAT, R_JUMP_SLOT = 257, 1025, 1026
SHN_COMMON = 0xFFF2


def elf_hash(name: bytes) -> int:
    h = 0
    for c in name:
        h = ((h << 4) + c) & 0xFFFFFFFF
        g = h & 0xF0000000
        h = (h ^ (g >> 24)) & ~g & 0xFFFFFFFF
    return h


def gnu_hash(name: bytes) -> int:
    h = 5381
    for c in name:
        h = (h * 33 + c) & 0xFFFFFFFF
    return h


class Module:
    def __init__(self, label: str, image: bytes) -> None:
        self.label, self.image, self.tags = label, image, nso.linking(image)
        self.old = DT_HASH in self.tags
        if self.old:
            self.table = self.tags[DT_HASH]
            self.buckets, self.chains = struct.unpack_from("<II", image, self.table)
        elif DT_GNU_HASH in self.tags:
            # Two numbers, the filter's size and shift, the filter (8 bytes each), the buckets, and a hash for each symbol
            # from `first` on. The lowest bit of a hash marks the last one of its bucket. How many symbols there are isn't said.
            start = self.tags[DT_GNU_HASH]
            self.buckets, self.first, words, _shift = struct.unpack_from("<4I", image, start)
            self.table = start + 16 + 8 * words
            last = max((self.word(i) for i in range(self.buckets)), default=0)
            while last >= self.first and not self.word(self.buckets + last - self.first) & 1:
                last += 1
            self.chains = max(last + 1, self.first)
        else:
            raise nso.BadModule(f"{label} has no table of its names that this kit can read")

    def word(self, index: int) -> int:
        return struct.unpack_from("<I", self.image, self.table + 4 * index)[0]

    def symbol(self, index: int) -> tuple[bytes, int, int, int]:
        """name, info, visibility, section"""
        name, info, other, section = struct.unpack_from("<IBBH", self.image, self.tags[DT_SYMTAB] + 24 * index)
        start = self.tags[DT_STRTAB] + name
        return self.image[start:self.image.index(b"\0", start)], info, other & 3, section

    def value(self, index: int) -> tuple[int, int]:
        """address, size"""
        return struct.unpack_from("<QQ", self.image, self.tags[DT_SYMTAB] + 24 * index + 8)

    def find(self, name: bytes) -> int | None:
        """The first symbol of this name that is defined here."""
        if not self.old:
            wanted = gnu_hash(name)
            i = self.word(wanted % self.buckets) if self.buckets else 0
            while i:
                there = self.word(self.buckets + i - self.first)
                if there | 1 == wanted | 1 and self.symbol(i)[0] == name and self.symbol(i)[3] not in (0, SHN_COMMON):
                    return i
                i = 0 if there & 1 else i + 1
            return None
        i = self.word(2 + elf_hash(name) % self.buckets)
        while i:
            found, _info, _visibility, section = self.symbol(i)
            if section not in (0, SHN_COMMON) and found == name:
                return i
            i = self.word(2 + self.buckets + i)
        return None

    def address(self, name: str) -> int | None:
        found = self.find(name.encode())
        return None if found is None else self.value(found)[0]

    def references(self) -> set[int]:
        """The symbols that the linker must fill in."""
        out = set()
        for table, size in ((DT_RELA, DT_RELASZ), (DT_JMPREL, DT_PLTRELSZ)):
            if table in self.tags:
                for at in range(self.tags[table], self.tags[table] + self.tags.get(size, 0), 24):
                    info = struct.unpack_from("<Q", self.image, at + 8)[0]
                    if info & 0xFFFFFFFF in (R_ABS64, R_GLOB_DAT, R_JUMP_SLOT):
                        out.add(info >> 32)
        return out

    def names(self) -> tuple[set[str], set[str]]:
        """(asked for, offered to others)"""
        asked, offered = set(), set()
        for i in range(1, self.chains):
            name, info, _visibility, section = self.symbol(i)
            if name:
                (offered if section and info >> 4 else asked if not section else set()).add(name.decode("ascii", "replace"))
        return asked, offered


def bind(user: Module, order: list[Module]) -> dict[str, str | None]:
    """For each name that `user` needs: the label of the module that answers it."""
    result: dict[str, str | None] = {}
    for index in user.references():
        name, _info, visibility, _section = user.symbol(index)
        answer = None
        for module in ([user] if visibility else order):
            found = module.find(name)
            # A local symbol doesn't count, and the search goes on in the next module.
            if found is not None and (visibility or module.symbol(found)[1] >> 4):
                answer = module.label
                break
        result[name.decode("ascii", "replace")] = answer
    return result


class Calls:
    """Which function calls which, inside one module. A function without a symbol, as nearly all inner ones are in newer
    libraries, starts where the table for unwinding says so, or where something calls it. What is left counts as one block per gap."""

    def __init__(self, module: Module) -> None:
        image, tags = module.image, module.tags
        self.module = module
        self.functions = sorted(module.value(i) for i in range(1, module.chains) if module.symbol(i)[3] and module.symbol(i)[1] & 15 == 2)
        slots = {}
        for at in range(tags[DT_JMPREL], tags[DT_JMPREL] + tags[DT_PLTRELSZ], 24):
            offset, info = struct.unpack_from("<QQ", image, at)
            slots[offset] = module.symbol(info >> 32)[0]
        end = min(tags[t] for t in (DT_HASH, DT_GNU_HASH, DT_STRTAB, DT_SYMTAB) if t in tags) // 4
        code = struct.unpack_from(f"<{end}I", image, 0)
        # A function of another module is called through a stub: adrp x16, page; ldr x17, [x16, offset]; ...
        stubs = {}
        for i in range(end - 1):
            a, b = code[i], code[i + 1]
            if a & 0x9F00001F == 0x90000010 and b & 0xFFC003FF == 0xF9400211:
                page = (a >> 5 & 0x7FFFF) << 2 | a >> 29 & 3
                page -= page >> 20 << 21
                slot = (4 * i & ~0xFFF) + (page << 12) + ((b >> 10 & 0xFFF) << 3)
                if slot in slots:
                    stubs[4 * i] = slots[slot]
        self.starts = [f[0] for f in self.functions]
        called = {4 * (i + (w & 0x3FFFFFF) - ((w >> 25 & 1) << 26)) for i, w in enumerate(code) if w >> 26 == 0x25}
        unnamed = sorted(a for a in called | set(nso.unwinding(image)) if 0 <= a < 4 * end and not self.block(a)[1])
        self.starts = sorted({*self.starts, *unnamed})
        after = dict(zip(self.starts, [*self.starts[1:], 4 * end]))
        self.functions = sorted([*self.functions, *((a, after[a] - a) for a in unnamed)])  # (each up to the next one)
        self.starts = [f[0] for f in self.functions]
        self.edges: dict[tuple[int, bool], set[tuple[int, bool] | bytes]] = {}
        for i, word in enumerate(code):
            if word >> 26 in (0x05, 0x25):  # b, bl
                offset = (word & 0x3FFFFFF) - ((word >> 25 & 1) << 26)
                target = 4 * (i + offset)
                here, there = self.block(4 * i), stubs.get(target) or self.block(target)
                if there != here:
                    self.edges.setdefault(here, set()).add(there)

    def block(self, address: int) -> tuple[int, bool]:
        i = bisect.bisect_right(self.starts, address) - 1
        start, size = self.functions[i] if i >= 0 else (0, 0)
        return start, address < start + max(size, 4)

    def direct(self, name: bytes) -> set[bytes]:
        """What the function calls by name, itself."""
        found = self.module.find(name)
        return set() if found is None else {n for n in self.edges.get(self.block(self.module.value(found)[0]), ()) if isinstance(n, bytes)}

    def path(self, start: bytes, targets: set[bytes]) -> list[str] | None:
        """How a call to `start` could reach one of `targets` by name."""
        todo, seen = [(start, [start.decode()])], {start}
        while todo:
            name, steps = todo.pop()
            found = self.module.find(name)
            if found is None:
                continue
            first = self.block(self.module.value(found)[0])
            blocks, visited = [first], {first}
            while blocks:
                for after in self.edges.get(blocks.pop(), ()):
                    if isinstance(after, tuple):
                        if after not in visited:
                            visited.add(after)
                            blocks.append(after)
                    elif after in targets:
                        return steps + [after.decode()]
                    elif after not in seen:
                        seen.add(after)
                        todo.append((after, steps + [after.decode()]))
        return None


def problems(game: list[Module], sdk: Module, ours: Module, order: list[Module], from_game: set[str], known: set[str] = frozenset()) -> list[str]:
    """What would go wrong with our module among the game's. `game`: the game's own modules. `order`: all of them, as they
    are loaded. `from_game`: the names that ours wants from the game itself. `known`: all that the kit has a function for, asked
    for by this game or not."""
    found: list[str] = []
    if DT_PLTGOT in ours.tags:
        found.append("our module has a table that the linker would write to")
    without = [m for m in order if m is not ours]
    asked, offered = ours.names()
    labels = {m.label for m in game}
    for user in game:
        before, after = bind(user, without), bind(user, order)
        changed = {n: (before[n], after[n]) for n in before if before[n] != after[n]}
        for name, (was, _now) in changed.items():
            if was != sdk.label:
                found.append(f"{user.label} gets {name} from {was or 'nobody'} today, not from the system's library")
        if early := offered & {n for n, by in after.items() if by != ours.label}:
            found.append(f"{user.label} would go past us for {', '.join(sorted(early))}")
    for name, by in sorted(bind(ours, order).items()):
        if by not in (labels if name in from_game else {sdk.label}) and not (name in from_game and by in (None, sdk.label)):
            found.append(f"our module gets {name} from {by or 'nobody'}")

    calls, ours_too = Calls(sdk), {n.encode() for n in offered}
    needed = {n.encode() for n in asked}
    for name in sorted(needed):
        if path := calls.path(name, ours_too):
            found.append("a function of ours would lead back to us: " + " -> ".join(path))
    for user in game:
        for name, by in sorted(bind(user, order).items()):
            if by == sdk.label and (path := calls.path(name.encode(), ours_too)):
                found.append("the game would also reach us by accident: " + " -> ".join(path))
    # A C name says nothing about its parameters. If the system's function calls something that we neither call nor replace,
    # we took it for another one.
    known_too = {n.encode() for n in known}
    for name in sorted(ours_too):
        if not name.startswith(b"_Z") and (strangers := calls.direct(name) - needed - ours_too - known_too):
            found.append(f"{name.decode()} is something else here: it calls {', '.join(sorted(s.decode() for s in strangers))}")
    return found
