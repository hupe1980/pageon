import asyncio

from pageon import AsyncBrowser


async def title(url: str) -> str:
    async with AsyncBrowser() as browser:
        tab = await browser.open(url)
        data = await tab.data()
        return str(data["title"])


async def main() -> None:
    urls = ["https://example.com", "https://shop.example/lamps"]
    print(await asyncio.gather(*(title(url) for url in urls)))


asyncio.run(main())
