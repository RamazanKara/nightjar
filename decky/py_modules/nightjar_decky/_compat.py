"""Compatibility shims for Decky's frozen plugin Python.

Decky Loader runs plugin backends on its own PyInstaller Python, which does not include
``xml.etree`` or ``shlex`` (nightjar#340). Use the real modules when they exist; otherwise
fall back to a minimal expat-backed element tree (``expat`` is present) covering exactly the
``fromstring`` / ``ParseError`` / ``tag`` / ``attrib`` / ``text`` / ``find`` / ``findall``
surface `host_probe` uses, and a ``shlex.join`` replacement for `launcher`.
"""

from __future__ import annotations

import re


try:
    import xml.etree.ElementTree as ET
except ImportError:  # Decky's frozen Python has no xml.etree.
    try:
        import xml.parsers.expat as _expat
    except ImportError:
        import pyexpat as _expat

    class _ParseError(Exception):
        """Raised when the expat fallback cannot parse the document."""

    class _Element:
        def __init__(self, tag: str, attrib: dict[str, str]) -> None:
            self.tag = tag
            self.attrib = attrib
            self.text: str | None = None
            self._children: list[_Element] = []
            self._text_parts: list[str] = []

        def find(self, tag: str) -> _Element | None:
            for child in self._children:
                if child.tag == tag:
                    return child
            return None

        def findall(self, tag: str) -> list[_Element]:
            return [child for child in self._children if child.tag == tag]

    def _fromstring(body: bytes) -> _Element:
        parser = _expat.ParserCreate()
        stack: list[_Element] = []
        root: list[_Element] = []

        def start(tag: str, attrib: dict[str, str]) -> None:
            element = _Element(tag, dict(attrib))
            if stack:
                stack[-1]._children.append(element)
            else:
                root.append(element)
            stack.append(element)

        def end(_tag: str) -> None:
            element = stack.pop()
            if element._text_parts:
                element.text = "".join(element._text_parts)

        def chardata(data: str) -> None:
            if stack:
                stack[-1]._text_parts.append(data)

        parser.StartElementHandler = start
        parser.EndElementHandler = end
        parser.CharacterDataHandler = chardata
        try:
            if isinstance(body, str):
                body = body.encode("utf-8")
            parser.Parse(body, True)
        except _expat.error as exc:
            raise _ParseError(str(exc)) from exc
        if len(root) != 1:
            raise _ParseError("document has no single root element")
        return root[0]

    class _ExpatET:
        ParseError = _ParseError
        fromstring = staticmethod(_fromstring)

    ET = _ExpatET  # type: ignore[assignment]


try:
    from shlex import join as shlex_join
except ImportError:  # Decky's frozen Python has no shlex.
    _UNSAFE_RE = re.compile(r"[^\w@%+=:,./-]", re.ASCII)

    def _quote(arg: str) -> str:
        if not arg:
            return "''"
        if _UNSAFE_RE.search(arg) is None:
            return arg
        return "'" + arg.replace("'", "'\"'\"'") + "'"

    def shlex_join(args) -> str:  # type: ignore[no-untyped-def]
        return " ".join(_quote(str(arg)) for arg in args)
