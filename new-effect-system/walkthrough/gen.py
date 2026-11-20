#!/usr/bin/env python3
"""Cuts the code excerpts and the trace excerpts that paper.tex asks for.

    \\src{Module}{Name}          a top-level item of src/Module.flix (or test/Module.flix):
                                 an enum, a type alias, an effect or a function
    \\src{Module}{Mod.name}      the function `name` of the module `Mod` in that file
    \\src{Module}{A+B.f+B.g}     several items, in the order given
    \\srcdoc{Module}{...}        the same, with the `///` comment of each item
    \\trace{program}{decl}       what the traced solver printed for one declaration (trace.log)

Each becomes a file in snip/, which paper.tex reads. An excerpt is found by name, not by
line number, so the paper follows the code when the code moves. Run this before LaTeX
(the Makefile does).
"""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..")
OUT = os.path.join(HERE, "snip")

KEYWORDS = {
    "pub", "def", "mod", "enum", "case", "match", "with", "type", "alias", "eff", "let",
    "if", "else", "foreach", "region", "run", "handler", "use", "and", "or", "not",
    "true", "false", "instance",
}
ESCAPES = {"\\": r"\PYZbs{}", "{": r"\PYZob{}", "}": r"\PYZcb{}"}
TOKEN = re.compile(r'(?P<comment>//.*$)|(?P<string>"(?:\\.|[^"\\])*")|(?P<word>[A-Za-z_][A-Za-z0-9_]*)')


def escape(text):
    return "".join(ESCAPES.get(c, c) for c in text)


def highlight(line):
    out, pos = [], 0
    for m in TOKEN.finditer(line):
        out.append(escape(line[pos:m.start()]))
        text = escape(m.group())
        if m.lastgroup == "comment":
            out.append(r"\PYc{" + text + "}")
        elif m.lastgroup == "string":
            out.append(r"\PYs{" + text + "}")
        elif m.group() in KEYWORDS:
            out.append(r"\PYk{" + text + "}")
        else:
            out.append(text)
        pos = m.end()
    out.append(escape(line[pos:]))
    return "".join(out)


def indent_of(line):
    return len(line) - len(line.lstrip())


def read_module(module):
    for folder in ("src", "test"):
        path = os.path.join(ROOT, folder, module + ".flix")
        if os.path.exists(path):
            with open(path, encoding="utf8") as f:
                return folder, f.read().split("\n")
    sys.exit(f"no file {module}.flix in src/ or test/")


def find_start(lines, module, name):
    """Returns the index of the line that declares `name`."""
    if "." in name:
        mod, fn = name.split(".", 1)
        inside = False
        for i, line in enumerate(lines):
            if re.match(rf"mod {re.escape(mod)} \{{", line):
                inside = True
            elif inside and line.startswith("}"):
                inside = False
            elif inside and re.match(rf"\s+(pub )?def {re.escape(fn)}\(", line):
                return i
        sys.exit(f"{module}.flix: no function `{fn}` in `mod {mod}`")
    for i, line in enumerate(lines):
        if re.match(rf"(pub )?(enum|type alias|eff|def) {re.escape(name)}\b", line):
            return i
    sys.exit(f"{module}.flix: no top-level `{name}`")


def item(lines, module, name, with_doc):
    """Returns (first, last), zero-based and inclusive: the item `name` with its comment."""
    start = find_start(lines, module, name)
    base = indent_of(lines[start])
    last = start
    for j in range(start + 1, len(lines)):
        line = lines[j]
        if not line.strip():
            continue
        if indent_of(line) > base:
            last = j
        elif line.strip() == "}" and indent_of(line) == base:
            last = j
            break
        else:
            break
    first = start
    while first > 0:
        above = lines[first - 1].strip()
        if above.startswith("///"):
            if not with_doc:
                break
        elif not above.startswith("//"):
            break
        first -= 1
    return first, last


def excerpt(module, names, with_doc):
    folder, lines = read_module(module)
    parts, ranges = [], []
    for name in names.split("+"):
        first, last = item(lines, module, name, with_doc)
        chosen = lines[first:last + 1]
        indent = min((indent_of(l) for l in chosen if l.strip()), default=0)
        parts.append("\n".join(highlight(l[indent:]) for l in chosen))
        ranges.append(f"{first + 1}" if first == last else f"{first + 1}--{last + 1}")
    where = ("line " if len(ranges) == 1 and "--" not in ranges[0] else "lines ") + ", ".join(ranges)
    return (
        f"\\srctag{{{folder}/{module}.flix, {where}}}\n"
        "\\begin{Verbatim}[commandchars=\\\\\\{\\}]\n" + "\n\n".join(parts) + "\n\\end{Verbatim}\n"
    )


def trace(program, decl):
    path = os.path.join(HERE, "trace.log")
    if not os.path.exists(path):
        sys.exit("trace.log is missing: run `make trace`")
    with open(path, encoding="utf8") as f:
        lines = f.read().split("\n")
    try:
        start = lines.index(f"######## {program}")
    except ValueError:
        sys.exit(f"trace.log has no program `{program}`")
    end = next(i for i in range(start + 1, len(lines)) if lines[i].startswith("######## "))
    section = lines[start + 1:end]
    try:
        first = section.index(f"#### {decl}")
    except ValueError:
        sys.exit(f"trace.log: program `{program}` has no declaration `{decl}`")
    last = next((i for i in range(first + 1, len(section)) if section[i].startswith("#### ")), len(section))
    body = dedupe(section[first + 1:last])
    return "\\begin{Log}[commandchars=\\\\\\{\\}]\n" + "\n".join(shade(l) for l in body) + "\n\\end{Log}\n"


def dedupe(lines):
    """Within one propagation, a step that repeats an earlier step is left out."""
    out, seen, i = [], set(), 0
    while i < len(lines):
        line = lines[i]
        if not line.startswith("  step") and not line.startswith("          emits"):
            if not line.startswith("  "):
                seen = set()
            out.append(line)
            i += 1
            continue
        j = i + 1
        while j < len(lines) and lines[j].startswith("          emits"):
            j += 1
        block = tuple(lines[i:j])
        if block not in seen:
            seen.add(block)
            out.extend(block)
        i = j
    return out


def shade(line):
    text = escape(line)
    if re.match(r"(propagate|close|default|stop|generated|givens|outlives|error)", line):
        word, _, rest = text.partition(" ")
        return r"\PYk{" + word + "} " + rest
    return text


def main():
    os.makedirs(OUT, exist_ok=True)
    with open(os.path.join(HERE, "paper.tex"), encoding="utf8") as f:
        text = f.read()
    count = 0
    for kind, module, names in sorted(set(re.findall(r"\\(src|srcdoc)\{(\w+)\}\{([\w.+]+)\}", text))):
        suffix = "-doc" if kind == "srcdoc" else ""
        with open(os.path.join(OUT, f"{module}-{names}{suffix}.tex"), "w", encoding="utf8") as f:
            f.write(excerpt(module, names, kind == "srcdoc"))
        count += 1
    for program, decl in sorted(set(re.findall(r"\\trace\{(\w+)\}\{([\w.]+)\}", text))):
        with open(os.path.join(OUT, f"trace-{program}-{decl}.tex"), "w", encoding="utf8") as f:
            f.write(trace(program, decl))
        count += 1
    print(f"{count} excerpts written to snip/")


if __name__ == "__main__":
    main()
