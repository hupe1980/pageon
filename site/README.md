# pageon website

[pageon documentation](https://hupe1980.github.io/pageon/docs/) and landing page, built with
[Zola 0.23.6](https://www.getzola.org). Run from the repository root.

```sh
cd site
zola serve      # http://127.0.0.1:1111, live reload
zola build      # → public/
python3 markdown.py  # each docs page as Markdown, and llms-full.txt
zola check --skip-external-links
python3 check.py  # Python 3.11+, checks metadata and sitemap after build
```

| Path | Purpose |
| --- | --- |
| `content/_index.md` | Landing page copy and examples |
| `content/docs/*.md` | Guides ordered by `extra.group` in `config.toml`, then by `weight` |
| `templates/` | `base.html` (head, SEO metadata, nav), `index.html`, `page.html`, `section.html` |
| `sass/main.scss` | All styles, light and dark |
| `markdown.py` | Writes `docs/*/index.md` and `llms-full.txt` for AI tools |
| `static/` | `site.js` (theme, copy, tabs, search), the logo, `og.png`, `llms.txt` (one line per docs page; `check.py` compares it with the front matter) |
| `og/og.html` | From the repository root, render the social card with `pageon fetch site/og/og.html --allow-files --screenshot site/static/og.png` |

`.github/workflows/site.yml` checks site changes and deploys from `main` to GitHub Pages.
Use Zola links so the production `/pageon/` prefix also works in local previews.
