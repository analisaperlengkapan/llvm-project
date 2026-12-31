#!/usr/bin/env python3
# Part of the LLVM Project, under the Apache License v2.0 with LLVM Exceptions.
# See https://llvm.org/LICENSE.txt for license information.
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""A small YAML subset, enough to find the keys of a workflow.

The gate only needs the block structure: mappings, sequences, quoted keys,
anchors/tags before a key, explicit `? key` entries, flow collections and
block scalars. It is deliberately not a general YAML parser. A construct it
does not understand raises `YamlError`, so callers fail closed; a partial tree
is never returned as a complete document.
"""

from __future__ import annotations

from dataclasses import dataclass, field


class YamlError(ValueError):
    """A construct this parser does not understand."""


@dataclass
class Node:
    """A parsed YAML node. `value` is raw for scalar nodes."""

    kind: str
    line: int
    value: str = ""
    entries: list[tuple[str, int, "Node"]] = field(default_factory=list)
    items: list["Node"] = field(default_factory=list)


@dataclass
class _Line:
    indent: int
    text: str
    number: int


def _is_item(text: str) -> bool:
    return text == "-" or text.startswith("- ")


def _quote_start(text: str, index: int) -> bool:
    prefix = text[:index]
    if not prefix.strip():
        return True
    return prefix.rstrip()[-1] in "[{,:?-"


def _strip_props(text: str) -> str:
    """Drop leading YAML node properties: &anchor, !tag, or both."""
    text = text.lstrip()
    while text and text[0] in "&!":
        parts = text.split(None, 1)
        text = parts[1].lstrip() if len(parts) > 1 else ""
    return text


def _find_colon(text: str) -> int:
    quote = None
    index = 0
    while index < len(text):
        char = text[index]
        if quote:
            if quote == "'" and char == "'":
                if index + 1 < len(text) and text[index + 1] == "'":
                    index += 2
                    continue
                quote = None
            elif quote == '"' and char == "\\":
                index += 2
                continue
            elif quote == '"' and char == '"':
                quote = None
        elif char in "'\"" and _quote_start(text, index):
            quote = char
        elif char == ":":
            return index
        index += 1
    return -1


def _unquote(text: str) -> str:
    text = text.strip()
    if len(text) >= 2 and text[0] == text[-1] and text[0] in "'\"":
        if text[0] == "'":
            return text[1:-1].replace("''", "'")
        return text[1:-1]
    return text


def _flow_end(text: str) -> int:
    """The index of the bracket that closes the flow collection at 0."""
    stack: list[str] = []
    quote = None
    index = 0
    while index < len(text):
        char = text[index]
        if quote:
            if quote == "'" and char == "'":
                if index + 1 < len(text) and text[index + 1] == "'":
                    index += 2
                    continue
                quote = None
            elif quote == '"' and char == "\\":
                index += 2
                continue
            elif quote == '"' and char == '"':
                quote = None
        elif char in "'\"" and _quote_start(text, index):
            quote = char
        elif char in "[{":
            stack.append(char)
        elif char in "]}":
            if not stack or {"[": "]", "{": "}"}[stack[-1]] != char:
                raise YamlError(f"unbalanced flow collection: {text!r}")
            stack.pop()
            if not stack:
                return index
        index += 1
    raise YamlError(f"unclosed flow collection: {text!r}")


def _split_flow(text: str) -> list[str]:
    parts = []
    start = 0
    stack: list[str] = []
    quote = None
    index = 0
    while index < len(text):
        char = text[index]
        if quote:
            if quote == "'" and char == "'":
                if index + 1 < len(text) and text[index + 1] == "'":
                    index += 2
                    continue
                quote = None
            elif quote == '"' and char == "\\":
                index += 2
                continue
            elif quote == '"' and char == '"':
                quote = None
        elif char in "'\"" and _quote_start(text, index):
            quote = char
        elif char in "[{":
            stack.append(char)
        elif char in "]}":
            if not stack or {"[": "]", "{": "}"}[stack[-1]] != char:
                raise YamlError(f"unbalanced flow collection: {text!r}")
            stack.pop()
        elif char == "," and not stack:
            parts.append(text[start:index])
            start = index + 1
        index += 1
    if stack or quote:
        raise YamlError(f"unbalanced flow collection: {text!r}")
    parts.append(text[start:])
    return parts


def _flow_value(text: str, number: int) -> Node:
    text = _strip_props(text)
    if text.startswith("*"):
        raise YamlError(f"alias {text!r} at line {number} is not resolved")
    if text.startswith(("[", "{")):
        return _parse_flow(text, number)
    return Node("scalar", number, value=_unquote(text))


def _parse_flow(text: str, number: int) -> Node:
    text = text.strip()
    if not text or text[0] not in "[{":
        raise YamlError(f"not a flow collection at line {number}: {text!r}")
    end = _flow_end(text)
    if text[end + 1:].strip():
        raise YamlError(f"trailing text after a flow collection at line {number}")
    inner = text[1:end]
    parts = [part.strip() for part in _split_flow(inner)]
    parts = [part for part in parts if part]
    if text[0] == "[":
        return Node("sequence", number, items=[_flow_value(part, number) for part in parts])
    entries = []
    for part in parts:
        colon = _find_colon(part)
        if colon <= 0:
            raise YamlError(f"flow mapping entry without a key at line {number}: {part!r}")
        key = _unquote(_strip_props(part[:colon]))
        entries.append((key, number, _flow_value(part[colon + 1:], number)))
    return Node("mapping", number, entries=entries)


def _consume_flow(lines: list[_Line], index: int, raw: str, number: int) -> tuple[Node, int]:
    text = raw
    cursor = index
    while True:
        try:
            node = _parse_flow(text, number)
            return node, cursor + 1
        except YamlError:
            if cursor + 1 >= len(lines):
                raise
            cursor += 1
            text += "\n" + lines[cursor].text


def _consume_block(lines: list[_Line], index: int, indent: int) -> int:
    cursor = index + 1
    while cursor < len(lines) and (not lines[cursor].text.strip() or lines[cursor].indent > indent):
        cursor += 1
    return cursor


def _looks_like_mapping(text: str) -> bool:
    text = _strip_props(text)
    if not text or text[0] in "[{":
        return False
    if text.startswith("?"):
        return True
    colon = _find_colon(text)
    return colon > 0 and (colon + 1 == len(text) or text[colon + 1].isspace())


def _value(lines: list[_Line], index: int, raw: str, number: int, indent: int) -> tuple[Node, int]:
    raw = _strip_props(raw)
    if raw.startswith("*"):
        raise YamlError(f"alias {raw!r} at line {number} is not resolved")
    if raw.startswith(("|", ">")):
        return Node("block", number), _consume_block(lines, index, indent)
    if raw.startswith(("[", "{")):
        return _consume_flow(lines, index, raw, number)
    if raw:
        return Node("scalar", number, value=_unquote(raw)), index + 1
    cursor = index + 1
    if cursor < len(lines) and lines[cursor].indent > indent:
        return _parse_block(lines, cursor, lines[cursor].indent)
    if cursor < len(lines) and lines[cursor].indent == indent and _is_item(lines[cursor].text):
        return _parse_sequence(lines, cursor, indent)
    return Node("scalar", number), cursor


def _parse_mapping(lines: list[_Line], index: int, indent: int) -> tuple[Node, int]:
    entries: list[tuple[str, int, Node]] = []
    number = lines[index].number if index < len(lines) else 0
    while index < len(lines):
        line = lines[index]
        if line.indent != indent or _is_item(line.text):
            break
        raw = line.text.strip()
        if raw.startswith("?"):
            key = _unquote(_strip_props(raw[1:]))
            key_line = line.number
            index += 1
            if index < len(lines) and lines[index].indent == indent and lines[index].text.lstrip().startswith(":"):
                value_raw = lines[index].text.lstrip()[1:]
                child, index = _value(lines, index, value_raw, lines[index].number, indent)
            else:
                child = Node("scalar", key_line)
            entries.append((key, key_line, child))
            continue
        colon = _find_colon(raw)
        if colon <= 0:
            break
        key = _unquote(_strip_props(raw[:colon]))
        child, index = _value(lines, index, raw[colon + 1:], line.number, indent)
        entries.append((key, line.number, child))
    return Node("mapping", number, entries=entries), index


def _parse_sequence(lines: list[_Line], index: int, indent: int) -> tuple[Node, int]:
    items: list[Node] = []
    number = lines[index].number if index < len(lines) else 0
    while index < len(lines) and lines[index].indent == indent and _is_item(lines[index].text):
        line = lines[index]
        after = line.text[1:]
        leading = len(after) - len(after.lstrip(" "))
        content = after.lstrip()
        content_indent = indent + 1 + leading
        probe = _strip_props(content)
        if not probe:
            child, index = _value(lines, index, "", line.number, indent)
        elif probe.startswith("*"):
            raise YamlError(f"alias {probe!r} at line {line.number} is not resolved")
        elif probe.startswith("?") or _looks_like_mapping(probe):
            # The first key of a block mapping is on the `- ` line; the rest
            # are at the item's content column, which may be past `- `.
            lines[index] = _Line(content_indent, probe, line.number)
            child, index = _parse_mapping(lines, index, content_indent)
        else:
            child, index = _value(lines, index, content, line.number, indent)
        items.append(child)
    return Node("sequence", number, items=items), index


def _parse_block(lines: list[_Line], index: int, indent: int) -> tuple[Node, int]:
    if index >= len(lines):
        return Node("scalar", 0), index
    if _is_item(lines[index].text):
        return _parse_sequence(lines, index, indent)
    return _parse_mapping(lines, index, indent)


def _skip_marker(text: str) -> bool:
    return text in ("---", "...") or text.startswith("%")


def parse(text: str) -> Node:
    """Parse a comment-free YAML document into a small node tree."""
    lines = []
    for number, raw in enumerate(text.splitlines(), 1):
        body = raw.rstrip()
        if not body.strip():
            continue
        indent = len(body) - len(body.lstrip(" "))
        lines.append(_Line(indent, body.strip(), number))
    # Directives and document markers are not part of the node tree. More
    # than one document is outside this parser's subset.
    index = 0
    while index < len(lines) and _skip_marker(lines[index].text):
        if lines[index].text == "---" and any(line.text == "---" for line in lines[index + 1:]):
            raise YamlError("more than one YAML document")
        index += 1
    if index >= len(lines):
        return Node("mapping", 0)
    if lines[index].text.startswith(("[", "{")):
        node, index = _consume_flow(lines, index, lines[index].text, lines[index].number)
    else:
        node, index = _parse_block(lines, index, lines[index].indent)
    while index < len(lines) and _skip_marker(lines[index].text):
        if lines[index].text == "---":
            raise YamlError("more than one YAML document")
        index += 1
    if index < len(lines):
        raise YamlError(f"unparsed YAML at line {lines[index].number}: {lines[index].text!r}")
    return node
