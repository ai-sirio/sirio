#!/usr/bin/env python3
"""Compare two theme dumps written by sirio_ui's `theme_dump` example.

Usage: compare-theme-dumps.py BEFORE_DIR AFTER_DIR

`ely.tsv` must be byte-identical: it is what Ely reads. `theme.txt` (spacing, radii,
typography, chrome) is compared field by field: a field on both sides must hold the same
value. `sirio.tsv` in the old vocabulary is mapped through
docs/testing/theme-ely-palette/rename.tsv; every token it holds must keep its value. In the
new vocabulary every `ely.*` row must equal the same combination's row in `ely.tsv`: Ely is
handed Sirio's palette.

What only one side has is reported and is not a mismatch:
  removed: bezel.txt   only BEFORE_DIR has it (the example no longer writes it); `bezel.txt` is
                       the one dump file that may be on one side only, and `added: bezel.txt`
                       is its mirror. When both sides have it, it must be byte-identical.
  added: NAME          a `theme.txt` field (`Radii.control`) or a `sirio.tsv` token
                       (`sirio.toggle_on_fill`) only the after dump holds; a token must be in every
                       combination the before dump has
`ely.tsv`, `theme.txt` and `sirio.tsv` must exist on both sides: a missing one is a mismatch, as is
a value or a combination that went missing. A file other than these four is not looked at.

Prints THEME DUMPS MATCH, or every difference and exits 1.
"""
import collections
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
RENAME = ROOT / "docs/testing/theme-ely-palette/rename.tsv"
# Files a dump may stop (or start) writing; when both sides have one it is byte-identical.
OPTIONAL = ("bezel.txt",)
REQUIRED = ("ely.tsv", "theme.txt", "sirio.tsv")


def rows(path):
    out = {}
    for line in path.read_text().splitlines():
        combo, token, *value = line.split("\t")
        out[(combo, token)] = tuple(value)
    return out


def is_new(table):
    return any(token.startswith(("ely.", "sirio.")) for _, token in table)


def renamed(table, rename):
    if is_new(table):
        return table
    out = {}
    for (combo, token), value in table.items():
        new = rename[token]
        if (combo, new) in out and out[(combo, new)] != value:
            raise SystemExit(f"{combo}: aliases of {new} disagree")
        out[(combo, new)] = value
    return out


def layout_fields(path):
    """`name -> value` for every field of the `{:#?}` prints in `theme.txt`.

    The name is the path of the struct and the fields it nests in: `Radii.control`,
    `Typography.code_weight.#1` (a value with no field name of its own).
    """
    fields, stack, unnamed = {}, [], collections.Counter()
    for raw in path.read_text().splitlines():
        line = raw.strip()
        if not line:
            continue
        if line.rstrip(",") in ("}", ")", "]"):
            stack.pop()
        elif line.endswith(("{", "(", "[")):
            stack.append(line.split(": ", 1)[0] if ": " in line else line[:-1].strip())
        elif ": " in line:
            key, value = line.split(": ", 1)
            fields[".".join(stack + [key])] = value.rstrip(",")
        else:
            parent = ".".join(stack)
            unnamed[parent] += 1
            fields[f"{parent}.#{unnamed[parent]}"] = line.rstrip(",")
    return fields


def main(before, after):
    rename = dict(
        line.split("\t")
        for line in RENAME.read_text().splitlines()
        if line and not line.startswith("#")
    )
    problems, notes = [], []
    for name in REQUIRED:
        for side, folder in (("before", before), ("after", after)):
            if not (folder / name).is_file():
                problems.append(f"{name} missing {side}")
    if problems:
        print("\n".join(problems))
        sys.exit(1)
    for name in OPTIONAL:
        had, has = (before / name).is_file(), (after / name).is_file()
        if had and not has:
            notes.append(f"removed: {name}")
        elif has and not had:
            notes.append(f"added: {name}")
        elif had and (before / name).read_bytes() != (after / name).read_bytes():
            problems.append(f"{name} differs")
    if (before / "ely.tsv").read_bytes() != (after / "ely.tsv").read_bytes():
        problems.append("ely.tsv differs")

    old_layout, new_layout = layout_fields(before / "theme.txt"), layout_fields(after / "theme.txt")
    for name, value in sorted(old_layout.items()):
        if name not in new_layout:
            problems.append(f"theme.txt: {name} missing after")
        elif new_layout[name] != value:
            problems.append(f"theme.txt: {name} {value} -> {new_layout[name]}")
    notes += [f"added: {name}" for name in sorted(set(new_layout) - set(old_layout))]

    raw_old, raw_new = rows(before / "sirio.tsv"), rows(after / "sirio.tsv")
    old, new = renamed(raw_old, rename), renamed(raw_new, rename)
    for key, value in sorted(old.items()):
        if key not in new:
            problems.append(f"sirio.tsv: {key} missing after")
        elif new[key] != value:
            problems.append(f"sirio.tsv: {key} {value} -> {new[key]}")
    if is_new(raw_old):
        combos = {combo for combo, _ in old}
        added = collections.defaultdict(set)
        for combo, token in new:
            if (combo, token) not in old:
                added[token].add(combo)
        for token, where in sorted(added.items()):
            notes.append(f"added: {token}")
            if where != combos:
                problems.append(
                    f"sirio.tsv: {token} is in {len(where)} of the {len(combos)} combinations"
                )
    if is_new(raw_new):
        ely = rows(after / "ely.tsv")
        for (combo, token), value in sorted(new.items()):
            if token.startswith("ely.") and ely.get((combo, token[4:])) != value:
                problems.append(f"{combo}: {token} is not what Ely holds")
    if notes or problems:
        print("\n".join(notes + problems))
    if problems:
        sys.exit(1)
    print("THEME DUMPS MATCH")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]))
