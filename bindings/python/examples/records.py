from dataclasses import dataclass
from typing import Annotated

from pageon import Browser, Ref, css


@dataclass
class Lamp:
    name: Annotated[str, css("h2")]
    price: Annotated[float | None, css(".price")]  # None when a page has no price
    add: Annotated[Ref, css("button")]


with Browser() as browser:
    tab = browser.open("https://shop.example/lamps")
    lamps = tab.extract(Lamp, items="article")
    cheapest = min(lamps, key=lambda lamp: lamp.price or float("inf"))
    print(cheapest.name, cheapest.price)
    print(tab.click(cheapest.add).observation)
