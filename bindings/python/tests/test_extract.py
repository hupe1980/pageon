"""``tab.extract`` into dataclasses and pydantic models, and the options that are values."""

from __future__ import annotations

import json
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Annotated

import pytest
from pageon import Browser, ExtractError, File, Ref, Secret, Url, css
from pageon._extract import schema_of
from test_browser import BIN, _html

needs_binary = pytest.mark.skipif(BIN is None, reason="build the binary: cargo build -p pageon")

PAGE = """<h1>Lamps</h1>
<article><h2>Desk lamp</h2><b class=price>EUR 1.001,50</b><i class=left>3 left</i><a href=/p/1>More</a>
  <button>Add</button>
  <ul><li class=size>S</li><li class=size>M</li></ul>
  <div class=review><q>Bright</q><b class=stars>5</b></div>
  <div class=review><q>Dim</q><b class=stars>2</b></div></article>
<article><h2>Floor lamp</h2><a href=/p/2>More</a><button>Add</button></article>"""


@dataclass
class Review:
    text: Annotated[str, css("q")]
    stars: Annotated[int, css(".stars")]


@dataclass
class Lamp:
    name: Annotated[str, css("h2")]
    price: Annotated[float | None, css(".price")]
    url: Annotated[Url, css("a")]
    path: Annotated[str, css("a", attr="href")]
    add: Annotated[Ref, css("button")]
    sizes: Annotated[list[str], css(".size")]
    reviews: Annotated[list[Review], css(".review")]
    left: Annotated[int, css(".left")] = 0
    seen: list[str] = field(default_factory=list)


@dataclass
class Priced:
    price: Annotated[float, css(".price")]


@pytest.fixture
def shop(tmp_path: Path) -> Path:
    log = {
        "version": 1,
        "user_agent": "",
        "exchanges": [_html("https://shop.test/", PAGE)],
        "clock": [1_800_000_000_000 + i * 1000 for i in range(256)],
        "random": list(range(1, 65)),
    }
    path = tmp_path / "shop.json"
    path.write_text(json.dumps(log))
    return path


@needs_binary
def test_records_become_instances(shop: Path) -> None:
    with Browser(binary=BIN, replay=shop) as browser:
        tab = browser.open("https://shop.test/")
        desk, floor = tab.extract(Lamp, items="article")
        assert (desk.name, desk.price, desk.left, desk.url) == ("Desk lamp", 1001.5, 3, "https://shop.test/p/1")
        assert desk.path == "/p/1" and desk.sizes == ["S", "M"]
        assert desk.reviews == [Review("Bright", 5), Review("Dim", 2)]
        assert (floor.price, floor.left, floor.sizes, floor.reviews) == (None, 0, [], [])
        assert tab.click(floor.add).line.startswith("ok click")

        @dataclass
        class Page:
            title: Annotated[str, css("h1")]

        assert tab.extract_one(Page) == Page("Lamps")
        # A schema as a dict gives dicts.
        names = {"fields": {"name": "h2"}}
        assert tab.extract(names, items="article") == [{"name": "Desk lamp"}, {"name": "Floor lamp"}]
        assert tab.extract({"items": "article", **names})[1] == {"name": "Floor lamp"}
        assert tab.extract_one({"fields": {"title": "h1"}}) == {"title": "Lamps"}


@needs_binary
def test_what_does_not_fit_is_named(shop: Path) -> None:
    @dataclass
    class Whole:
        price: Annotated[int | None, css(".price")]

    @dataclass
    class Stars:
        reviews: Annotated[list[Priced], css(".review")]

    with Browser(binary=BIN, replay=shop) as browser:
        tab = browser.open("https://shop.test/")
        for cls, record, name, why in (
            (Priced, 1, "price", "nothing on the page for '.price'"),
            (Whole, 0, "price", "1001.5 is no whole number"),
            (Stars, 0, "reviews[0].price", "nothing on the page"),
        ):
            with pytest.raises(ExtractError, match=why) as err:
                tab.extract(cls, items="article")
            assert (err.value.record, err.value.field) == (record, name)
        with pytest.raises(ValueError, match="extract_one"):
            tab.extract(Priced)  # type: ignore[call-overload]
        with pytest.raises(ValueError, match="one record"):
            tab.extract_one({"items": "article", "fields": {"name": "h2"}})


@needs_binary
def test_pydantic_models_validate(shop: Path) -> None:
    pydantic = pytest.importorskip("pydantic")

    class Lamp(pydantic.BaseModel):  # type: ignore[misc, name-defined]
        name: Annotated[str, css("h2")]
        price: Annotated[float, pydantic.Field(lt=100), css(".price")]

    with Browser(binary=BIN, replay=shop) as browser:
        tab = browser.open("https://shop.test/")
        with pytest.raises(ExtractError, match="less than 100") as err:
            tab.extract(Lamp, items="article:first-of-type")
        assert err.value.record == 0


@pytest.mark.parametrize(
    "kind", ["str", "dict[str, str]", "Annotated[dict[str, str], css('a')]", "Annotated[Part, css('a')]"]
)
def test_a_class_that_cannot_be_read_says_why(kind: str) -> None:
    @dataclass
    class Part:
        name: Annotated[str, css("b")]

    Bad = type("Bad", (), {"__annotations__": {"thing": eval(kind, {**globals(), "Part": Part})}})
    with pytest.raises(TypeError, match=r"Bad\.thing"):
        schema_of(dataclass(Bad), None)


def test_a_class_out_of_reach_is_named() -> None:
    @dataclass
    class Inner:
        name: Annotated[str, css("b")]

    @dataclass
    class Outer:
        parts: Annotated[list[Inner], css("a")]

    with pytest.raises(TypeError, match=r"Inner.*outside of a function"):
        schema_of(Outer, None)


def test_secrets_and_files_are_values(monkeypatch: pytest.MonkeyPatch) -> None:
    from pageon._options import held

    args, env = held(
        [Secret("my-shop", "https://shop.test", value="hunter2"), Secret("otp", "https://shop.test", totp=True)],
        [File("cv", "a=b.pdf", ["https://a.test", "https://b.test"])],
    )
    assert args == [
        "--file=cv@https://a.test,https://b.test=a=b.pdf",
        "--secret=my-shop@https://shop.test",
        "--secret=otp:totp@https://shop.test",
    ]
    assert env == {"PAGEON_SECRET_MY_SHOP": "hunter2"}
    assert "hunter2" not in repr(Secret("shop", "https://shop.test", value="hunter2"))
    with pytest.raises(TypeError, match="Secret"):
        held(["shop@https://shop.test"], [])  # type: ignore[list-item]


@pytest.mark.parametrize("local", ["example.com", "https://user@localhost", "ftp://localhost", "10.0.0.1:80", ""])
def test_local_names_an_app_on_this_machine(local: str) -> None:
    with pytest.raises(ValueError, match="local"):
        Browser(binary=sys.executable, local=local)
