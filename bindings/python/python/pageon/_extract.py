"""Extraction into classes: a class gives the schema, and the records become its instances."""

from __future__ import annotations

import types
from collections.abc import Mapping
from dataclasses import MISSING, dataclass, fields, is_dataclass
from typing import Annotated, Any, NewType, TypeVar, Union, get_args, get_origin, get_type_hints

from ._native import PageonError

T = TypeVar("T")

Ref = NewType("Ref", str)
"""The type of a field that holds an element's ref, ready for ``tab.click``."""
Url = NewType("Url", str)
"""The type of a field that holds a link's address, resolved against the page."""


@dataclass(frozen=True)
class css:
    """Where a field's value is: ``Annotated[str, css("h2")]``.

    ``css()`` is the record's own element; ``attr`` reads an attribute instead of the text. For a
    list of a nested class, the selector names each item.
    """

    selector: str | None = None
    attr: str | None = None


class ExtractError(PageonError):
    """A record does not fit its class. ``record`` is its position, ``field`` the field at fault."""

    def __init__(self, message: str, record: int, field: str) -> None:
        super().__init__(f"record {record}, {field}: {message}")
        self.record = record
        self.field = field


_KINDS: dict[Any, str] = {str: "text", int: "number", float: "number", Ref: "ref", Url: "url"}


@dataclass(frozen=True)
class _Field:
    name: str
    where: css
    kind: Any
    """A key of ``_KINDS``, or the nested class."""
    many: bool
    optional: bool


def _is_class(kind: Any) -> bool:
    return isinstance(kind, type) and (is_dataclass(kind) or hasattr(kind, "model_validate"))


def _fields(cls: type[Any]) -> list[_Field]:
    if not _is_class(cls):
        raise TypeError(f"{cls!r} is no dataclass and no pydantic model")
    if is_dataclass(cls):
        try:
            hints = get_type_hints(cls, include_extras=True)
        except NameError as e:
            raise TypeError(f"{cls.__name__}: {e}: define the class it names outside of a function") from e
        given = {f.name: hints[f.name] for f in fields(cls) if f.init}
        # A default stands in for a value the page does not have.
        spare = {f.name for f in fields(cls) if f.default is not MISSING or f.default_factory is not MISSING}
    else:
        model: Mapping[str, Any] = getattr(cls, "model_fields", {})
        # pydantic has resolved the types, and keeps what stood beside them.
        given = {n: Annotated[f.annotation, None, *f.metadata] for n, f in model.items()}
        spare = {n for n, f in model.items() if not f.is_required()}
    out: list[_Field] = []
    for name, hint in given.items():
        where = next((m for m in get_args(hint)[1:] if isinstance(m, css)), None) if _annotated(hint) else None
        if where is None:
            if name in spare:
                continue
            raise TypeError(f'{cls.__name__}.{name} names no element: write Annotated[..., css("h2")]')
        kind, optional = _bare(hint)
        many = get_origin(kind) is list
        if many:
            kind = _bare(get_args(kind)[0])[0]
        if kind not in _KINDS and not _is_class(kind):
            raise TypeError(f"{cls.__name__}.{name}: {kind!r} cannot be read from a page")
        out.append(_Field(name, where, kind, many, optional or name in spare))
    if not out:
        raise TypeError(f'{cls.__name__} has no field with css("...")')
    return out


def _annotated(hint: Any) -> bool:
    return get_origin(hint) is Annotated


def _bare(hint: Any) -> tuple[Any, bool]:
    """The type without ``Annotated`` and ``| None``, and whether it had the latter."""
    if _annotated(hint):
        hint = get_args(hint)[0]
    if get_origin(hint) in (Union, types.UnionType):
        kinds = [k for k in get_args(hint) if k is not type(None)]
        if len(kinds) == 1 and len(kinds) < len(get_args(hint)):
            return _bare(kinds[0])[0], True
    return hint, False


def schema_of(cls: type[Any], items: str | None) -> dict[str, Any]:
    """The schema that reads ``cls`` from each element ``items`` selects, or from the page."""
    out: dict[str, Any] = {}
    for f in _fields(cls):
        spec: dict[str, Any]
        if f.kind in _KINDS:
            spec = {"type": _KINDS[f.kind]}
            if f.where.selector is not None:
                spec["css"] = f.where.selector
            if f.where.attr is not None:
                spec["attr"] = f.where.attr
            if f.many:
                spec["all"] = True
        elif f.many and f.where.selector is not None:
            spec = schema_of(f.kind, f.where.selector)
        else:
            raise TypeError(f'{cls.__name__}.{f.name}: a nested class is read as list[...] with css("each item")')
        out[f.name] = spec
    return {"fields": out} if items is None else {"items": items, "fields": out}


def build(cls: type[T], record: Mapping[str, Any], at: int, path: str = "") -> T:
    """An instance of ``cls`` from a record of the page."""
    values: dict[str, Any] = {}
    for f in _fields(cls):
        value, name = record.get(f.name), path + f.name
        if value is None:
            if not f.optional:
                raise ExtractError(f"nothing on the page for {f.where.selector!r}", at, name)
            continue
        if f.many:
            value = [_one(f, v, at, f"{name}[{i}]") for i, v in enumerate(value)]
        else:
            value = _one(f, value, at, name)
        values[f.name] = value
    validate = getattr(cls, "model_validate", None)
    try:
        return validate(values) if validate is not None else cls(**values, **_nones(cls, values))
    except (TypeError, ValueError) as e:
        raise ExtractError(str(e), at, path.rstrip(".") or cls.__name__) from e


def _nones(cls: type[Any], values: Mapping[str, Any]) -> dict[str, None]:
    """``None`` for the fields of a dataclass that have no default and no value."""
    needed = (f for f in fields(cls) if f.init and f.default is MISSING and f.default_factory is MISSING)
    return {f.name: None for f in needed if f.name not in values}


def _one(f: _Field, value: Any, at: int, name: str) -> Any:
    if f.kind is int:
        if value != int(value):
            raise ExtractError(f"{value} is no whole number", at, name)
        return int(value)
    return build(f.kind, value, at, name + ".") if f.kind not in _KINDS else value
