from pageon import Browser

with Browser() as browser:
    tab = browser.open("https://example.com")
    print(tab.observe())  # what an agent reads, each control with a ref: link e1 "Learn more"
    print(tab.click("e1").observation)  # the page after the click
